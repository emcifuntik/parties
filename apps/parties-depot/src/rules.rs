//! What a token has to say: one set of rules for whoever uploads, one for
//! whoever deletes.

use crate::token::{Claims, TokenError};

/// The event that starts a run by hand.
const EVENT: &str = "workflow_dispatch";
/// The environment the job that uploads runs in. GitHub lets the operator
/// say there who may approve it, and from which branches.
const ENVIRONMENT: &str = "release";
/// The machines of GitHub, and not one of somebody's own.
const MACHINE: &str = "github-hosted";

/// A set of rules for a token.
pub trait Rules {
    /// Whom the token speaks for, when it is good.
    type Sender;

    /// Where the keys of its issuer are.
    fn keys_address(&self) -> String;

    /// Checks everything the token says at `now`, but for its signature.
    ///
    /// # Errors
    ///
    /// [`TokenError::Claim`] with the first claim that does not fit.
    fn check(&self, claims: &Claims, now: u64) -> Result<Self::Sender, TokenError>;
}

/// The run of GitHub's that may upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GithubRules {
    /// The issuer: GitHub.
    pub issuer: String,
    /// Whom the token is for: the address of this Depot.
    pub audience: String,
    /// `owner/name`.
    pub repository: String,
    /// Its number. It stays with the repository, while a name that was given
    /// up can be taken by somebody else.
    pub repository_id: String,
    /// The file of the workflow.
    pub workflow: String,
    /// The branches it may run on.
    pub branches: Vec<String>,
}

/// The run that uploads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    /// The commit it works on.
    pub commit: String,
    /// Its number.
    pub number: String,
}

impl Rules for GithubRules {
    type Sender = Run;

    fn keys_address(&self) -> String {
        format!("{}/.well-known/jwks", self.issuer)
    }

    fn check(&self, claims: &Claims, now: u64) -> Result<Run, TokenError> {
        claims.must_be("iss", &self.issuer)?;
        claims.must_be_for(&self.audience)?;
        claims.must_hold_at(now)?;
        claims.must_be("repository_id", &self.repository_id)?;
        claims.must_be("repository", &self.repository)?;
        claims.must_be("event_name", EVENT)?;
        claims.must_be("environment", ENVIRONMENT)?;
        let on = claims.text("ref")?;
        let is_open = |branch: &String| on.strip_prefix("refs/heads/") == Some(branch);
        if !self.branches.iter().any(is_open) {
            return Err(TokenError::Claim("ref"));
        }
        // The workflow of the very branch it runs on.
        let workflow = format!("{}/{}@{on}", self.repository, self.workflow);
        claims.must_be("workflow_ref", &workflow)?;
        // The job is one of that file, and not of another that it calls.
        claims.may_be("job_workflow_ref", &workflow)?;
        claims.may_be("runner_environment", MACHINE)?;
        let (commit, number) = (claims.text("sha")?, claims.text("run_number")?);
        if !is_commit(commit) {
            return Err(TokenError::Claim("sha"));
        }
        if number.is_empty()
            || number.len() > 20
            || !number.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err(TokenError::Claim("run_number"));
        }
        Ok(Run {
            commit: commit.to_owned(),
            number: number.to_owned(),
        })
    }
}

/// Whether `text` names a commit: 40 hexadecimal digits, or 64 in a
/// repository with SHA-256.
fn is_commit(text: &str) -> bool {
    matches!(text.len(), 40 | 64)
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whoever Cloudflare Access let in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessRules {
    /// The team: `https://<team>.cloudflareaccess.com`.
    pub team: String,
    /// The application, by its audience tag.
    pub audience: String,
    /// Where the page that asks is: the address of this Depot.
    pub origin: String,
}

impl Rules for AccessRules {
    /// Who it is stays in the token.
    type Sender = ();

    fn keys_address(&self) -> String {
        format!("{}/cdn-cgi/access/certs", self.team)
    }

    fn check(&self, claims: &Claims, now: u64) -> Result<(), TokenError> {
        claims.must_be("iss", &self.team)?;
        claims.must_be_for(&self.audience)?;
        claims.must_hold_at(now)
    }
}

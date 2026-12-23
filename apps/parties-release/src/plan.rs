//! What a release that was asked for by hand comes to, before anything is
//! built: whether the version and the channel are ones, whether the version
//! may go there, and what is still to be done for it.
//!
//! | The version is | Then |
//! |---|---|
//! | higher than the one on the channel | It is built and published |
//! | the one on the channel | It is never built again: what is out stays as it is. It can be offered to another share of the users, 0 takes it back, and what an earlier try left undone is finished |
//! | lower | It is refused: on a channel nobody is offered an older version |
//!
//! A release for `stable` goes to `beta` too, unless something newer is
//! there: `beta` is what is out before `stable`, and never less than it.

use std::path::Path;

use parties_update::release_files::target_of;
use parties_update::{Channel, Manifest, ReleaseKey, Version, parse_version};

use crate::feed::{check_channel, read_manifest};
use crate::licences::Product;
use crate::{ReleaseError, feed};

/// The first version of this client. The numbers before it are another
/// program's, whose users get nothing from this feed.
const FIRST_MAJOR: u64 = 2;

/// What was asked for, as it was typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wish {
    /// The version.
    pub version: String,
    /// The channel.
    pub channel: String,
    /// The share of the users in percent. Without one a new release goes to
    /// everybody, and one that is out stays with the share it has.
    pub rollout: Option<String>,
}

/// What is to be done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// The version, read.
    pub version: Version,
    /// Where it goes: first the channel that was asked for.
    pub channels: Vec<Channel>,
    /// The share of the users.
    pub rollout: u8,
    /// The manifest the version is out with on that channel. Without one it
    /// has to be built.
    pub out: Option<Manifest>,
}

/// Judges `wish` by the manifests in the folder `feed`: the ones that are
/// out now, each in the folder of its channel. One that is not there means
/// that nothing is.
///
/// # Errors
///
/// A [`ReleaseError`] that says what to type instead. It never repeats a text
/// that could not be read.
pub fn plan(wish: &Wish, key: &ReleaseKey, feed: &Path) -> Result<Plan, ReleaseError> {
    let refuse = |what: String| Err(ReleaseError::refused(what));
    let Some(version) = parse_version(&wish.version) else {
        return refuse(
            "the version is not one: type three numbers, such as 2.1.0, or a test version, \
             such as 2.1.0-beta.1"
                .to_owned(),
        );
    };
    let Some(channel) = Channel::parse(&wish.channel) else {
        return refuse(
            "the channel is not one: type stable, beta, or the name of a feature in small \
             letters, digits and hyphens, such as new-mixer"
                .to_owned(),
        );
    };
    let typed = wish.rollout.as_deref().map(read_rollout).transpose()?;
    if version.major < FIRST_MAJOR {
        return refuse(format!(
            "{version} is not a version of this client: they begin with 2"
        ));
    }
    if !parties_resources_build::takes_version(&wish.version) {
        return refuse(format!(
            "{version} has a number above {}, and Windows takes none for a program: type \
             smaller ones",
            u16::MAX
        ));
    }
    check_channel(&channel, &version)?;

    let there = read_manifest(feed, &channel, key)?;
    let out = there
        .as_ref()
        .filter(|manifest| manifest.version == version);
    if let Some(newer) = there.as_ref().filter(|there| there.version > version) {
        return refuse(format!(
            "{} is out on {channel} already: type a version that is higher",
            newer.version
        ));
    }
    let sister = match channel {
        Channel::Stable => Some(Channel::Beta),
        Channel::Beta => Some(Channel::Stable),
        Channel::Feature(_) => None,
    };
    let there_too = match &sister {
        Some(sister) => read_manifest(feed, sister, key)?.map(|manifest| manifest.version),
        None => None,
    };
    if let Some(sister) = &sister
        && out.is_none()
        && there_too.as_ref() == Some(&version)
    {
        return refuse(format!(
            "{version} is out on {sister} already, and a version is built once: type a higher \
             one for {channel}"
        ));
    }
    let rollout = match (typed, out) {
        (Some(0), None) => {
            return refuse(format!(
                "a rollout of 0 takes a release back, and {version} is not out on {channel}"
            ));
        }
        (Some(typed), _) => typed,
        (None, Some(out)) => out.rollout,
        (None, None) => 100,
    };
    let goes_to_beta = channel == Channel::Stable
        && match &there_too {
            // What is not there cannot be taken back.
            None => rollout > 0,
            Some(there) => *there == version || (rollout > 0 && *there < version),
        };
    let mut channels = vec![channel];
    if goes_to_beta {
        channels.push(Channel::Beta);
    }
    Ok(Plan {
        version,
        channels,
        rollout,
        out: out.cloned(),
    })
}

fn read_rollout(text: &str) -> Result<u8, ReleaseError> {
    feed::parse_rollout(text).ok_or_else(|| {
        ReleaseError::refused("the rollout is not one: type a whole number from 0 to 100")
    })
}

impl Plan {
    /// The files of the release that is out, as the feed has them: the
    /// packages, and the bills of materials that go with them.
    #[must_use]
    pub fn files(&self) -> Vec<String> {
        let packages = self.out.iter().flat_map(|out| &out.packages);
        let version = self.version.to_string();
        let mut files = Vec::new();
        for package in packages {
            files.push(package.name.clone());
            if let Some(target) = target_of(&package.platform) {
                files.extend(Product::Client.bill_names(&version, target));
            }
        }
        files
    }

    /// The plan as lines `name=value`, the way a step of a workflow takes
    /// them. Every value is made of letters, digits, `.`, `-`, `_` and spaces.
    #[must_use]
    pub fn lines(&self) -> String {
        let channels: Vec<&str> = self.channels.iter().map(Channel::as_str).collect();
        let data = self.out.as_ref().map(|out| out.data.to_string());
        [
            ("version", self.version.to_string()),
            ("channels", channels.join(" ")),
            ("build", self.out.is_none().to_string()),
            ("rollout", self.rollout.to_string()),
            ("data", data.unwrap_or_default()),
            ("files", self.files().join(" ")),
        ]
        .map(|(name, value)| format!("{name}={value}"))
        .join("\n")
    }
}

#[cfg(test)]
mod tests;

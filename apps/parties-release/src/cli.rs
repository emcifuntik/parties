//! The command line.

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::SystemTime;

use parties_update::{Channel, ReleaseKey, SignedAt};

use crate::licences::{self, Product};
use crate::windows::Order;
use crate::{ReleaseError, feed, key, macos, windows};

/// What `parties-release` says about itself.
pub const HELP: &str = "\
Makes a release of the Parties client.

  parties-release keygen <FILE>
      Make the release key and write it into the new file FILE. Do it once,
      on an offline machine or medium, and keep a second copy: without the
      key no client can be updated. Only its public half is printed.

  parties-release public-key <FILE>
      Print the public half of the release key in FILE.

  parties-release windows --out <DIR> --feed <URL> --key <HEX>
                          [--sign-with <PROGRAM> [--publisher <NAME>]]
  parties-release windows --out <DIR> --without-updates
                          [--sign-with <PROGRAM>]
      Build the Windows installer of the version in the workspace.
        --feed       The https:// folder the client looks for updates in
        --key        The public release key the client trusts
        --sign-with  A program that signs the executable it is called with
        --publisher  The name in that certificate; the client then installs
                     nothing that is signed by another

  parties-release macos-app --binary <FILE> --out <DIR>
                            [--sign-with <IDENTITY>]
      Put the built client FILE into the bundle Parties.app in DIR and sign
      it: with an identity of the keychain, or for this machine only.

  parties-release macos-image --binary <FILE> --out <DIR>
                              [--sign-with <IDENTITY>
                               [--notarise-with <PROFILE>]]
      The same, and the disk image people download beside it.
        --notarise-with  Have Apple look at the image, with the credentials
                         that `xcrun notarytool store-credentials <PROFILE>`
                         put into the keychain

  parties-release licences <client|server> --out <DIR> [--target <TRIPLE>]
      Write what a package has to say about the work of other people:
      THIRD-PARTY-NOTICES.txt with the licences of all of it, and a software
      bill of materials (CycloneDX) for each program. It fails, and names
      the crate, when a licence has no text. The target is this machine's
      unless another is named. The command `windows` does this by itself.

  parties-release manifest --secret <FILE> --out <DIR>
                           --channel <stable|beta> [--channel ...]
                           [--rollout <PERCENT>] <PACKAGE>...
      Sign a release: write the manifests into DIR, with the packages
      beside them. A release for everybody goes to both channels. Run it
      again with another percentage to offer it to more users; 0 stops it.
      The manifests carry the time of this machine's clock, and clients
      refuse one that is older than another they saw: the clock must be right.

  parties-release verify --key <HEX> <DIR>
      Check a feed on the disk the way a client will.
";

/// What was asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// `keygen`.
    Keygen(PathBuf),
    /// `public-key`.
    PublicKey(PathBuf),
    /// `windows`.
    Windows(Order),
    /// `macos-app`.
    MacosApp(macos::Order),
    /// `macos-image`.
    MacosImage {
        /// What the bundle in it is made of.
        order: macos::Order,
        /// The profile of the keychain with the credentials for Apple.
        notarise_with: Option<String>,
    },
    /// `licences`.
    Licences {
        /// What is shipped.
        product: Product,
        /// What it is built for; this machine when not given.
        target: Option<String>,
        /// The folder the files are put into.
        out: PathBuf,
    },
    /// `manifest`.
    Manifest {
        /// The file of the release key.
        secret: PathBuf,
        /// The folder of the feed.
        out: PathBuf,
        /// The channels the release goes to.
        channels: Vec<Channel>,
        /// The share of the users it is offered to, in percent.
        rollout: u8,
        /// The packages.
        packages: Vec<PathBuf>,
    },
    /// `verify`.
    Verify {
        /// The public release key.
        key: ReleaseKey,
        /// The folder of the feed.
        folder: PathBuf,
    },
    /// `--help`.
    Help,
}

/// The command line is not one.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct CliError(String);

fn wrong<T>(what: impl Into<String>) -> Result<T, CliError> {
    Err(CliError(what.into()))
}

/// The arguments of one command: options with a value, and the rest.
struct Given {
    options: Vec<(String, OsString)>,
    rest: Vec<PathBuf>,
}

impl Given {
    /// Sorts `args`. `with_value` and `alone` are the options the command
    /// knows.
    fn read(
        args: impl Iterator<Item = OsString>,
        with_value: &[&str],
        alone: &[&str],
    ) -> Result<Self, CliError> {
        let mut given = Self {
            options: Vec::new(),
            rest: Vec::new(),
        };
        let mut args = args;
        while let Some(arg) = args.next() {
            let name = arg.to_str().unwrap_or_default().to_owned();
            if with_value.contains(&name.as_str()) {
                let Some(value) = args.next() else {
                    return wrong(format!("{name} needs a value"));
                };
                given.options.push((name, value));
            } else if alone.contains(&name.as_str()) {
                given.options.push((name, OsString::new()));
            } else if name.starts_with('-') {
                return wrong(format!("unknown option {name}"));
            } else {
                given.rest.push(arg.into());
            }
        }
        Ok(given)
    }

    /// Every value of an option, taken out.
    fn all(&mut self, name: &str) -> Vec<OsString> {
        let (found, others) = std::mem::take(&mut self.options)
            .into_iter()
            .partition(|(option, _)| option == name);
        self.options = others;
        found.into_iter().map(|(_, value)| value).collect()
    }

    /// The value of an option that is given once at most.
    fn one(&mut self, name: &str) -> Result<Option<OsString>, CliError> {
        let mut found = self.all(name);
        if found.len() > 1 {
            return wrong(format!("{name} is given twice"));
        }
        Ok(found.pop())
    }

    fn text(&mut self, name: &str) -> Result<Option<String>, CliError> {
        self.one(name)?
            .map(|value| value.into_string())
            .transpose()
            .or_else(|_| wrong(format!("{name} is not text")))
    }

    fn needed(&mut self, name: &str) -> Result<PathBuf, CliError> {
        match self.one(name)? {
            Some(value) => Ok(value.into()),
            None => wrong(format!("{name} is missing")),
        }
    }

    /// The only argument that is no option.
    fn only(self, what: &str) -> Result<PathBuf, CliError> {
        match <[PathBuf; 1]>::try_from(self.rest) {
            Ok([path]) => Ok(path),
            Err(_) => wrong(format!("name one {what}")),
        }
    }
}

/// Reads the arguments after the name of the program.
///
/// # Errors
///
/// A [`CliError`].
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command, CliError> {
    let mut args = args.into_iter();
    let Some(command) = args.next() else {
        return wrong("name a command");
    };
    Ok(match command.to_str().unwrap_or_default() {
        "--help" | "-h" | "help" => Command::Help,
        "keygen" => Command::Keygen(Given::read(args, &[], &[])?.only("file")?),
        "public-key" => Command::PublicKey(Given::read(args, &[], &[])?.only("file")?),
        "windows" => {
            let mut given = Given::read(
                args,
                &["--out", "--feed", "--key", "--publisher", "--sign-with"],
                &["--without-updates"],
            )?;
            if !given.rest.is_empty() {
                return wrong("this command takes options only");
            }
            Command::Windows(Order {
                out: given.needed("--out")?,
                feed: given.text("--feed")?,
                key: given.text("--key")?,
                publisher: given.text("--publisher")?,
                sign_with: given.one("--sign-with")?.map(PathBuf::from),
                without_updates: given.one("--without-updates")?.is_some(),
            })
        }
        "macos-app" | "macos-image" => {
            let image = command == "macos-image";
            let known: &[_] = &["--binary", "--out", "--sign-with", "--notarise-with"];
            let mut given = Given::read(args, &known[..if image { 4 } else { 3 }], &[])?;
            if !given.rest.is_empty() {
                return wrong("this command takes options only");
            }
            let order = macos::Order {
                binary: given.needed("--binary")?,
                out: given.needed("--out")?,
                sign_with: given.text("--sign-with")?,
            };
            if image {
                Command::MacosImage {
                    order,
                    notarise_with: given.text("--notarise-with")?,
                }
            } else {
                Command::MacosApp(order)
            }
        }
        "licences" => {
            let mut given = Given::read(args, &["--target", "--out"], &[])?;
            let (target, out) = (given.text("--target")?, given.needed("--out")?);
            let name = given.only("product")?;
            let Some(product) = name.to_str().and_then(Product::from_name) else {
                return wrong("the product is client or server");
            };
            Command::Licences {
                product,
                target,
                out,
            }
        }
        "manifest" => {
            let mut given =
                Given::read(args, &["--secret", "--out", "--channel", "--rollout"], &[])?;
            let mut channels = Vec::new();
            for slug in given.all("--channel") {
                match slug.to_str().and_then(Channel::from_slug) {
                    Some(channel) if !channels.contains(&channel) => channels.push(channel),
                    Some(_) => return wrong("--channel names one twice"),
                    None => return wrong("--channel is stable or beta"),
                }
            }
            if channels.is_empty() {
                return wrong("--channel is missing");
            }
            let rollout = match given.text("--rollout")? {
                None => 100,
                Some(text) => match text.parse() {
                    Ok(percent) if percent <= 100 => percent,
                    _ => return wrong("--rollout is a number from 0 to 100"),
                },
            };
            let (secret, out) = (given.needed("--secret")?, given.needed("--out")?);
            if given.rest.is_empty() {
                return wrong("name the packages of the release");
            }
            Command::Manifest {
                secret,
                out,
                channels,
                rollout,
                packages: given.rest,
            }
        }
        "verify" => {
            let mut given = Given::read(args, &["--key"], &[])?;
            let key = given
                .text("--key")?
                .and_then(|text| ReleaseKey::parse(&text));
            let Some(key) = key else {
                return wrong("--key is the public release key of 64 hexadecimal digits");
            };
            Command::Verify {
                key,
                folder: given.only("folder")?,
            }
        }
        other => return wrong(format!("unknown command {other}")),
    })
}

/// Does what was asked for, and returns what to say about it.
///
/// # Errors
///
/// A [`ReleaseError`].
pub fn run(command: &Command) -> Result<String, ReleaseError> {
    Ok(match command {
        Command::Help => HELP.trim_end().to_owned(),
        Command::Keygen(path) => {
            let public = key::generate(path)?;
            format!(
                "The release key is in {}. Keep it offline, with a second copy.\n\
                 Its public half, for --key:\n{public}",
                path.display()
            )
        }
        Command::PublicKey(path) => key::read(path)?.public().to_string(),
        Command::Windows(order) => {
            let setup = windows::build(order)?;
            let signed = if order.sign_with.is_some() {
                ""
            } else {
                "\nIt has no Authenticode signature: Windows warns whoever starts it."
            };
            format!("{}{signed}", setup.display())
        }
        Command::MacosApp(order) => macos::bundle(order)?.display().to_string(),
        Command::MacosImage {
            order,
            notarise_with,
        } => {
            let image = macos::image(order, notarise_with.as_deref())?;
            let seen = if notarise_with.is_some() {
                ""
            } else {
                "\nApple did not look at it: a Mac that downloads it refuses to open it."
            };
            format!("{}{seen}", image.display())
        }
        Command::Licences {
            product,
            target,
            out,
        } => {
            let target = target.clone().map_or_else(licences::host, Ok)?;
            let papers = licences::papers(*product, &target)?;
            let written = licences::write(&papers, out)?;
            let written = written.iter().map(|path| path.display().to_string());
            written.collect::<Vec<_>>().join("\n")
        }
        Command::Manifest {
            secret,
            out,
            channels,
            rollout,
            packages,
        } => {
            let signed = SignedAt::of(SystemTime::now()).ok_or_else(|| {
                ReleaseError::refused("the clock of this machine is wrong: a manifest is dated")
            })?;
            feed::sign(
                &key::read(secret)?,
                channels,
                *rollout,
                signed,
                packages,
                out,
            )?;
            format!(
                "The feed is in {}. Put the packages on the server first, and the \
                 manifests last.",
                out.display()
            )
        }
        Command::Verify { key, folder } => feed::verify(key, folder)?.join("\n"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(args: &[&str]) -> Result<Command, CliError> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn every_command_is_read() {
        let key = parties_update::ReleaseSecret::generate()
            .expect("a key")
            .public();
        let digits = key.to_string();
        assert_eq!(
            read(&["keygen", "e/release.key"]),
            Ok(Command::Keygen("e/release.key".into()))
        );
        assert_eq!(
            read(&["public-key", "release.key"]),
            Ok(Command::PublicKey("release.key".into()))
        );
        assert_eq!(
            read(&["macos-app", "--out", "out", "--binary", "parties"]),
            Ok(Command::MacosApp(macos::Order {
                binary: "parties".into(),
                out: "out".into(),
                sign_with: None,
            }))
        );
        assert_eq!(
            read(&[
                "macos-image",
                "--notarise-with",
                "profile",
                "--sign-with",
                "identity",
                "--out",
                "out",
                "--binary",
                "parties",
            ]),
            Ok(Command::MacosImage {
                order: macos::Order {
                    binary: "parties".into(),
                    out: "out".into(),
                    sign_with: Some("identity".to_owned()),
                },
                notarise_with: Some("profile".to_owned()),
            })
        );
        assert_eq!(
            read(&[
                "windows",
                "--feed",
                "https://u.example",
                "--out",
                "out",
                "--key",
                &digits,
                "--sign-with",
                "sign.cmd",
                "--publisher",
                "Parties",
            ]),
            Ok(Command::Windows(Order {
                out: "out".into(),
                feed: Some("https://u.example".to_owned()),
                key: Some(digits.clone()),
                publisher: Some("Parties".to_owned()),
                sign_with: Some("sign.cmd".into()),
                without_updates: false,
            }))
        );
        assert_eq!(
            read(&[
                "manifest",
                "--secret",
                "release.key",
                "--channel",
                "stable",
                "--channel",
                "beta",
                "--rollout",
                "5",
                "--out",
                "feed",
                "setup.exe",
            ]),
            Ok(Command::Manifest {
                secret: "release.key".into(),
                out: "feed".into(),
                channels: vec![Channel::Stable, Channel::Beta],
                rollout: 5,
                packages: vec!["setup.exe".into()],
            })
        );
        assert_eq!(
            read(&["verify", "feed", "--key", &digits]),
            Ok(Command::Verify {
                key,
                folder: "feed".into()
            })
        );
        assert_eq!(
            read(&["licences", "server", "--out", "dist"]),
            Ok(Command::Licences {
                product: Product::Server,
                target: None,
                out: "dist".into(),
            })
        );
        assert_eq!(
            read(&["licences", "client", "--target", "a-b-c", "--out", "dist"]),
            Ok(Command::Licences {
                product: Product::Client,
                target: Some("a-b-c".to_owned()),
                out: "dist".into(),
            })
        );
        assert_eq!(read(&["--help"]), Ok(Command::Help));
    }

    #[test]
    fn a_command_line_that_is_not_one_does_nothing() {
        for args in [
            &[][..],
            &["release"],
            &["keygen"],
            &["keygen", "one", "two"],
            &["keygen", "--print", "one"],
            &["macos-app", "--out", "out"],
            &["macos-app", "--out", "out", "--binary", "one", "two"],
            &[
                "macos-app",
                "--out",
                "out",
                "--binary",
                "one",
                "--notarise-with",
                "two",
            ],
            &["macos-image", "--out", "out"],
            &["windows"],
            &["windows", "--out"],
            &["windows", "--out", "one", "--out", "two"],
            &["windows", "--out", "one", "two"],
            &["manifest", "--secret", "s", "--out", "o", "p"],
            &[
                "manifest",
                "--secret",
                "s",
                "--out",
                "o",
                "--channel",
                "nightly",
                "p",
            ],
            &[
                "manifest",
                "--secret",
                "s",
                "--out",
                "o",
                "--channel",
                "beta",
            ],
            &[
                "manifest",
                "--secret",
                "s",
                "--out",
                "o",
                "--channel",
                "beta",
                "--rollout",
                "101",
                "p",
            ],
            &["licences", "--out", "dist"],
            &["licences", "server"],
            &["licences", "toaster", "--out", "dist"],
            &["verify", "feed"],
            &["verify", "feed", "--key", "00"],
        ] {
            assert!(read(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn the_key_is_never_said() {
        let temp = tempfile::tempdir().expect("a directory");
        let path = temp.path().join("release.key");
        let said = run(&Command::Keygen(path.clone())).expect("a key");
        let file = std::fs::read_to_string(&path).expect("read");
        let secret = file.lines().nth(1).expect("the key");
        assert!(!said.contains(secret));
        let public = run(&Command::PublicKey(path)).expect("the public half");
        assert!(said.contains(&public) && public != secret);
    }
}

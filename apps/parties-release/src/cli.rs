//! The command line.

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::SystemTime;

use parties_update::{Channel, ReleaseKey, SignedAt};

use crate::feed::Terms;
use crate::licences::{self, Product};
use crate::macos::Notary;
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
                          [--channel <NAME>]
                          [--sign-with <PROGRAM> [--publisher <NAME>]]
  parties-release windows --out <DIR> --without-updates
                          [--sign-with <PROGRAM>]
      Build the Windows installer of the version in the workspace.
        --feed       The https:// folder the client looks for updates in
        --key        The public release key the client trusts
        --channel    The channel the client is made for, `stable` if none is
                     named: `stable`, `beta` or the name of a feature. It is
                     what a client follows whose user chose nothing
        --sign-with  A program that signs the executable it is called with
        --publisher  The name in that certificate; the client then installs
                     nothing that is signed by another

  parties-release windows-programs --out <DIR> --feed <URL> --key <HEX>
                                   [--channel <NAME>] [--publisher <NAME>]
  parties-release windows-programs --out <DIR> --without-updates
  parties-release windows-installer --programs <DIR> --out <DIR>
                                    [--publisher <NAME>]
      The same in two parts, for a build that signs on another machine: the
      first puts what the installer is made of into DIR, the second packs it.
      Sign the .exe files of the first in between, and the installer after the
      second. With --publisher the second takes only what that name signed.

  parties-release macos-app --binary <FILE> --out <DIR>
                            [--sign-with <IDENTITY>] [--do-not-start]
      Put the built client FILE into the bundle Parties.app in DIR and sign
      it: with an identity of the keychain, or for this machine only.
        --do-not-start  Do not ask the client for its version, for a machine
                        where it must not run beside the key. Ask it where it
                        was built: `parties --version`

  parties-release macos-image --binary <FILE> --out <DIR>
                              [--sign-with <IDENTITY>
                               [--notarise-with <PROFILE>
                                [--keychain <FILE>]]]
                              [--do-not-start]
      The same, and the disk image people download beside it. Both say first
      which channel the client was made for: that is decided when it is built,
      by PARTIES_UPDATE_FEED, _KEY and _CHANNEL.
        --notarise-with  Have Apple look at the image, with the credentials
                         that `xcrun notarytool store-credentials <PROFILE>`
                         put into the keychain
        --keychain       The keychain that has them, if not the usual one

  parties-release licences <client|server> --out <DIR> [--target <TRIPLE>]
      Write what a package has to say about the work of other people:
      THIRD-PARTY-NOTICES.txt with the licences of all of it, and a software
      bill of materials (CycloneDX) for each program. It fails, and names
      the crate, when a licence has no text. The target is this machine's
      unless another is named. The command `windows` does this by itself.

  parties-release manifest --secret <FILE> --out <DIR>
                           --channel <NAME> [--channel ...] --data <NUMBER>
                           [--rollout <PERCENT>] <PACKAGE>...
      Sign a release: write its manifest into the folder of each channel in
      DIR, with the packages beside it. A release for everybody goes to
      `stable` and `beta`; any other name is a feature, whose client is made
      for it (`windows --channel`) and goes there alone. A package says what
      its client was made for, and one that was made for another channel is
      refused. Run it again with another percentage to offer it to more
      users. 0 stops it, whatever its packages were made for. The manifest
      carries the time of this machine's clock, and clients refuse one that
      is older than another they saw: the clock must be right.
        --data  The version of the data the client opens, as
                `parties --data-version` prints it. Nobody whose data is
                newer is offered the release

  parties-release verify --key <HEX> <DIR>
      Check a feed on the disk the way a client will, and that every package
      was made for the channel it is on.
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
    /// `windows-programs`.
    WindowsPrograms(Order),
    /// `windows-installer`.
    WindowsInstaller {
        /// The folder `windows-programs` filled.
        programs: PathBuf,
        /// The folder the installer is put into.
        out: PathBuf,
        /// Who has to have signed the programs.
        publisher: Option<String>,
    },
    /// `macos-app`.
    MacosApp(macos::Order),
    /// `macos-image`.
    MacosImage {
        /// What the bundle in it is made of.
        order: macos::Order,
        /// Where the credentials for Apple are.
        notarise_with: Option<Notary>,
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
        /// Where the release goes, and to whom.
        terms: Terms,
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

    /// The same, of a command that takes options only.
    fn without_rest(self) -> Result<Self, CliError> {
        if self.rest.is_empty() {
            Ok(self)
        } else {
            wrong("this command takes options only")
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

/// Where a release goes, and to whom, out of the options of `manifest`.
fn terms(given: &mut Given) -> Result<Terms, CliError> {
    let mut channels = Vec::new();
    for name in given.all("--channel") {
        match name.to_str().and_then(Channel::parse) {
            Some(channel) if !channels.contains(&channel) => channels.push(channel),
            Some(_) => return wrong("--channel names one twice"),
            None => return wrong("--channel is stable, beta or the name of a feature"),
        }
    }
    if channels.is_empty() {
        return wrong("--channel is missing");
    }
    let Some(data) = given.text("--data")? else {
        return wrong("--data is missing: `parties --data-version` prints it");
    };
    let data = match data.parse() {
        Ok(data) if data > 0 => data,
        _ => return wrong("--data is a number from 1"),
    };
    let rollout = match given.text("--rollout")? {
        None => 100,
        Some(text) => match text.parse() {
            Ok(percent) if percent <= 100 => percent,
            _ => return wrong("--rollout is a number from 0 to 100"),
        },
    };
    Ok(Terms {
        channels,
        data,
        rollout,
    })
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
        "windows" | "windows-programs" => {
            let whole = command == "windows";
            let known: &[_] = &[
                "--out",
                "--feed",
                "--key",
                "--channel",
                "--publisher",
                "--sign-with",
            ];
            let known = &known[..if whole { 6 } else { 5 }];
            let mut given = Given::read(args, known, &["--without-updates"])?.without_rest()?;
            let order = Order {
                out: given.needed("--out")?,
                feed: given.text("--feed")?,
                key: given.text("--key")?,
                channel: given.text("--channel")?,
                publisher: given.text("--publisher")?,
                sign_with: given.one("--sign-with")?.map(PathBuf::from),
                without_updates: given.one("--without-updates")?.is_some(),
            };
            if whole {
                Command::Windows(order)
            } else {
                Command::WindowsPrograms(order)
            }
        }
        "windows-installer" => {
            let known = &["--programs", "--out", "--publisher"];
            let mut given = Given::read(args, known, &[])?.without_rest()?;
            Command::WindowsInstaller {
                programs: given.needed("--programs")?,
                out: given.needed("--out")?,
                publisher: given.text("--publisher")?,
            }
        }
        "macos-app" | "macos-image" => {
            let image = command == "macos-image";
            let known: &[_] = &[
                "--binary",
                "--out",
                "--sign-with",
                "--notarise-with",
                "--keychain",
            ];
            let known = &known[..if image { 5 } else { 3 }];
            let mut given = Given::read(args, known, &["--do-not-start"])?.without_rest()?;
            let order = macos::Order {
                binary: given.needed("--binary")?,
                out: given.needed("--out")?,
                sign_with: given.text("--sign-with")?,
                do_not_start: given.one("--do-not-start")?.is_some(),
            };
            if image {
                let keychain = given.one("--keychain")?.map(PathBuf::from);
                let notarise_with = match given.text("--notarise-with")? {
                    Some(profile) => Some(Notary { profile, keychain }),
                    None if keychain.is_some() => {
                        return wrong("--keychain is where the profile of --notarise-with is");
                    }
                    None => None,
                };
                Command::MacosImage {
                    order,
                    notarise_with,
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
            let known = &["--secret", "--out", "--channel", "--data", "--rollout"];
            let mut given = Given::read(args, known, &[])?;
            let terms = terms(&mut given)?;
            let (secret, out) = (given.needed("--secret")?, given.needed("--out")?);
            if given.rest.is_empty() {
                return wrong("name the packages of the release");
            }
            Command::Manifest {
                secret,
                out,
                terms,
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
        Command::WindowsPrograms(order) => {
            windows::programs(order)?;
            format!(
                "What the installer is made of is in {}. Nothing of it is signed.",
                order.out.display()
            )
        }
        Command::WindowsInstaller {
            programs,
            out,
            publisher,
        } => {
            let setup = windows::installer(programs, out, publisher.as_deref())?;
            format!("{}\nIt is not signed.", setup.display())
        }
        Command::MacosApp(order) => macos::bundle(order)?.to_string(),
        Command::MacosImage {
            order,
            notarise_with,
        } => {
            let image = macos::image(order, notarise_with.as_ref())?;
            let seen = if notarise_with.is_some() {
                ""
            } else {
                "\nApple did not look at it: a Mac that downloads it refuses to open it."
            };
            format!("{image}{seen}")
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
            terms,
            packages,
        } => {
            let signed = SignedAt::of(SystemTime::now()).ok_or_else(|| {
                ReleaseError::refused("the clock of this machine is wrong: a manifest is dated")
            })?;
            feed::sign(&key::read(secret)?, terms, signed, packages, out)?;
            let not_checked = if terms.offers_nothing() {
                "\nThe release is offered to nobody. Whether its packages were made for these \
                 channels was not checked: `verify` does."
            } else {
                ""
            };
            format!(
                "The feed is in {}. Put the packages on the server first, and the \
                 manifests last.{not_checked}",
                out.display()
            )
        }
        Command::Verify { key, folder } => feed::verify(key, folder)?.join("\n"),
    })
}

#[cfg(test)]
mod tests;

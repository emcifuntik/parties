//! What `parties-release` says about itself.

/// The text of `--help`.
pub const HELP: &str = "\
Makes a release of the Parties client.

  parties-release keygen <FILE>
      Make the release key and write it into the new file FILE. Do it once,
      onto a medium that is kept offline, and keep a second copy: without
      the key no client can be updated. The release workflow gets the text of
      the file as a secret. Only the public half is printed.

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

  parties-release licences <client|server|android> --out <DIR> [--target <TRIPLE>]
      Write what a package has to say about the work of other people:
      THIRD-PARTY-NOTICES.txt with the licences of all of it, and a software
      bill of materials (CycloneDX) for each program. It fails, and names
      the crate, when a licence has no text. The target is this machine's
      unless another is named. The command `windows` does this by itself.
      `android` writes licences.json too, for the page of the client, and
      reads what Gradle wrote about the Java libraries (:app:javaLibraries)
      and the NDK in ANDROID_NDK_HOME.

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
        --secret  The file of the release key, or - to read it from the
                  standard input
        --data    The version of the data the client opens, as
                  `parties --data-version` prints it. Nobody whose data is
                  newer is offered the release

  parties-release take-back --secret <FILE> <DIR>
      Sign every manifest in DIR again so that its release is offered to
      nobody. The packages need not be there. Clients that have it keep it.
      --secret is the one of `manifest`.

  parties-release verify --key <HEX> <DIR>
      Check a feed on the disk the way a client will, and that every package
      was made for the channel it is on.

  parties-release plan --key <HEX> --version <VERSION> --channel <NAME>
                       [--rollout <PERCENT>] <DIR>
      Say what a release comes to, before anything is built, as lines
      `name=value` for a workflow: where it goes, whether it has to be built,
      to how many users. DIR has the manifests that are out now. A version
      that is out is never built again: it can be offered to another share
      of the users, and 0 takes it back.
";

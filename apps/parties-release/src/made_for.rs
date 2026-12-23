//! Which channel a client and its package were made for, and whether that
//! goes where it is offered.
//!
//! A package that is signed into another channel cannot be taken back from
//! the clients that follow it: they are offered the version they run again
//! and again, or follow a feature nobody asked for from then on
//! ([`parties_update::made_for`]). So it is read here out of the package
//! itself, whatever the command line says about it.

use std::fs;
use std::path::Path;

use parties_update::bundle::Bundle;
use parties_update::mac::image_made_for;
use parties_update::made_for::read_mark;
use parties_update::manifest::MAX_PACKAGE_LEN;
use parties_update::{Channel, MadeFor};

use crate::macos::identifier;
use crate::{ReleaseError, file};

/// What the client with the executable `bytes`, which is at `path`, was made
/// for: whoever packs it writes that on the package.
pub fn of_client(path: &Path, bytes: &[u8]) -> Result<MadeFor, ReleaseError> {
    read_mark(bytes).ok_or_else(|| {
        ReleaseError::refused(format!(
            "{} does not say which channel it was made for: it is not the client, or \
             PARTIES_UPDATE_CHANNEL was not the name of a channel when it was built",
            path.display()
        ))
    })
}

/// What the client in the package at `path` was made for.
fn of_package(path: &Path) -> Result<MadeFor, ReleaseError> {
    if fs::metadata(path).map_err(file(path))?.len() > MAX_PACKAGE_LEN {
        return Err(ReleaseError::refused(format!(
            "{} is larger than what a client fetches",
            path.display()
        )));
    }
    let bytes = fs::read(path).map_err(file(path))?;
    let said = Bundle::inside(&bytes)
        .map(|bundle| bundle.made_for)
        .or_else(|| image_made_for(identifier(&bytes)?));
    said.ok_or_else(|| {
        ReleaseError::refused(format!(
            "{} does not say which channel its client was made for: it is not a package of \
             this command (windows, windows-installer or macos-image)",
            path.display()
        ))
    })
}

/// Refuses the package at `path` when one of `channels` is not what its client
/// was made for.
pub fn check_package(path: &Path, channels: &[Channel]) -> Result<(), ReleaseError> {
    let made_for = of_package(path)?;
    let Some(channel) = channels.iter().find(|channel| !made_for.goes_to(channel)) else {
        return Ok(());
    };
    let name = path.display();
    Err(ReleaseError::refused(match made_for {
        MadeFor::NoUpdates => format!(
            "the client in {name} was built without an updater: whoever takes it from the feed \
             gets no update after it"
        ),
        MadeFor::Channel(own) => format!(
            "the client in {name} was made for {own} and does not go to {channel}: whoever takes \
             it there is offered it again without end, or follows {own} from then on. Build it \
             for {channel} (`--channel`, or PARTIES_UPDATE_CHANNEL on a Mac)"
        ),
    }))
}

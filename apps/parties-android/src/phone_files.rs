//! The bridge to `Files.java`: the choice of the system, the application that
//! has a chosen file, and the folder of the downloads.

use std::path::{Path, PathBuf};

use jni::objects::JString;
use jni::{JValue, jni_sig, jni_str};

use crate::copies::{NotCopied, Provider};
use crate::downloads::Folder;
use crate::files::{FilesOfPhone, Wanted};
use crate::java::{Activity, JavaError, Object, text_lines, with_java};

/// What `Files.copy` answers for a whole copy and for a phone that is full.
/// Anything else is a file that could not be read.
const COPIED: i32 = 0;
const NO_ROOM: i32 = 1;

/// The object of `Files.java` that belongs to the activity.
pub struct PhoneFiles(Object);

impl PhoneFiles {
    /// The one of this activity.
    ///
    /// # Errors
    ///
    /// Java is not there or refused.
    pub fn of(activity: &Activity) -> Result<Self, JavaError> {
        activity
            .owned(jni_str!("files"), jni_sig!("()Lapp/parties/client/Files;"))
            .map(Self)
    }

    /// The directory for what the system may delete when it needs room.
    ///
    /// # Errors
    ///
    /// Java is not there.
    pub fn cache(&self) -> Result<PathBuf, JavaError> {
        with_java(|env| {
            let path = env
                .call_method(
                    &*self.0,
                    jni_str!("cache"),
                    jni_sig!("()Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            env.cast_local::<JString>(path)?.try_to_string(env)
        })
        .map(PathBuf::from)
    }
}

impl Provider for PhoneFiles {
    fn name_of(&self, address: &str) -> Option<String> {
        let name = with_java(|env| {
            let address = env.new_string(address)?;
            let name = env
                .call_method(
                    &*self.0,
                    jni_str!("nameOf"),
                    jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
                    &[JValue::Object(&address)],
                )?
                .l()?;
            if name.is_null() {
                return Ok(None);
            }
            env.cast_local::<JString>(name)?
                .try_to_string(env)
                .map(Some)
        });
        name.unwrap_or_else(|error| {
            tracing::warn!(%error, "a chosen file has no name");
            None
        })
    }

    fn free_bytes(&self) -> u64 {
        let free = with_java(|env| {
            env.call_method(&*self.0, jni_str!("freeBytes"), jni_sig!("()J"), &[])?
                .j()
        });
        free.ok().and_then(|free| free.try_into().ok()).unwrap_or(0)
    }

    fn copy(&self, address: &str, to: &Path, most: u64) -> Result<(), NotCopied> {
        let to = to.to_str().ok_or(NotCopied::Unreadable)?;
        let most = i64::try_from(most).unwrap_or(i64::MAX);
        let copied = with_java(|env| {
            let (address, to) = (env.new_string(address)?, env.new_string(to)?);
            env.call_method(
                &*self.0,
                jni_str!("copy"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;J)I"),
                &[
                    JValue::Object(&address),
                    JValue::Object(&to),
                    JValue::Long(most),
                ],
            )?
            .i()
        });
        match copied {
            Ok(COPIED) => Ok(()),
            Ok(NO_ROOM) => Err(NotCopied::NoRoom),
            Ok(_) => Err(NotCopied::Unreadable),
            Err(error) => {
                tracing::warn!(%error, "a chosen file could not be copied");
                Err(NotCopied::Unreadable)
            }
        }
    }
}

impl FilesOfPhone for PhoneFiles {
    fn choose(&self, number: i32, wanted: Wanted) -> bool {
        let most = match wanted {
            Wanted::Files { most } => i32::try_from(most).unwrap_or(i32::MAX),
            Wanted::Picture => 1,
        };
        let asked = with_java(|env| {
            env.call_method(
                &*self.0,
                jni_str!("choose"),
                jni_sig!("(IZI)V"),
                &[
                    JValue::Int(number),
                    JValue::Bool(wanted == Wanted::Picture),
                    JValue::Int(most),
                ],
            )?
            .v()
        });
        if let Err(error) = &asked {
            tracing::warn!(%error, "the user was not asked for files");
        }
        asked.is_ok()
    }

    fn downloads(&self) -> Option<Folder> {
        // Whether all applications share it, and its path.
        let told = with_java(|env| text_lines(env, &self.0, jni_str!("downloads")));
        match told {
            Ok(told) => match told.as_slice() {
                [shared, path] => Some(Folder {
                    path: PathBuf::from(path),
                    shared: shared == "true",
                }),
                _ => None,
            },
            Err(error) => {
                tracing::warn!(%error, "there is no folder for downloads");
                None
            }
        }
    }
}

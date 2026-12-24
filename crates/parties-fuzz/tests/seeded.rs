//! Every harness over its committed corpus and over inputs made from it
//! with a fixed seed.
//!
//! | Variable | Meaning |
//! |---|---|
//! | `PARTIES_FUZZ_SECONDS` | How long each target runs, instead of its number of inputs |
//! | `PARTIES_FUZZ_SEED` | Another seed |
//! | `PARTIES_FUZZ_TARGET` | Only the targets whose name contains this |
//! | `PARTIES_FUZZ_KEEP` | A directory that gets each input before it runs, for a parser that ends the program |

use std::time::Duration;

use parties_fuzz::alloc::Counting;
use parties_fuzz::runner::{Budget, corpus, run};
use parties_fuzz::target;

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The seed of the ordinary run.
const SEED: u64 = 0x5041_5254_4945_5332;

fn variable(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

fn check(name: &str) {
    if variable("PARTIES_FUZZ_TARGET").is_some_and(|wanted| !name.contains(&wanted)) {
        return;
    }
    let target = target(name).expect("a target");
    let seed = variable("PARTIES_FUZZ_SEED").map_or(SEED, |seed| seed.parse().expect("a number"));
    let budget = variable("PARTIES_FUZZ_SECONDS").map_or(Budget::Inputs(target.inputs), |time| {
        Budget::Time(Duration::from_secs(time.parse().expect("seconds")))
    });
    // The harnesses run in the thread of the test: a stack overflow of a
    // parser ends the program, which is what it deserves.
    match run(target, &corpus(name), seed, budget) {
        Ok(report) => println!(
            "{name}: {} inputs, {} places, {:.2} s",
            report.inputs,
            report.places,
            report.took.as_secs_f64()
        ),
        Err(failure) => {
            let file = std::env::temp_dir().join(format!("parties-fuzz-{name}.bin"));
            let kept = std::fs::write(&file, &failure.input).is_ok();
            panic!(
                "{name}, seed {seed}, input {}: {}\n{} bytes{}: {}",
                failure.index,
                failure.message,
                failure.input.len(),
                if kept {
                    format!(", kept in {}", file.display())
                } else {
                    String::new()
                },
                failure.input[..failure.input.len().min(400)].escape_ascii()
            );
        }
    }
}

/// A test per target.
macro_rules! targets {
    ($($(#[$condition:meta])? $name:ident)*) => {
        $(
            $(#[$condition])?
            #[test]
            fn $name() {
                check(stringify!($name));
            }
        )*

        /// A target nobody runs covers nothing.
        #[test]
        fn every_target_is_run() {
            let mut run = vec![$($(#[$condition])? stringify!($name)),*];
            let mut known: Vec<&str> = parties_fuzz::targets::ALL
                .iter()
                .copied()
                .flatten()
                .map(|target| target.name)
                .collect();
            run.sort_unstable();
            known.sort_unstable();
            assert_eq!(run, known);
        }
    };
}

targets! {
    varint
    frame
    client_frame
    server_frame
    client_handshake
    server_handshake
    bulk_answer
    transfer_header
    datagram
    video_header
    server_query
    text_rules
    join_link
    join_code
    join_code_fields
    key_texts
    recovery_phrase
    server_statements
    opus_packet
    voice_stream
    wav
    picture_header
    server_config
    metrics_request
    operator_files
    operator_values
    chat_search
    update_manifest
    update_features
    update_package
    #[cfg(feature = "client")] chat_message
    #[cfg(feature = "client")] video_stream
    #[cfg(feature = "client")] annexb
    #[cfg(feature = "client")] av1_obu
    #[cfg(feature = "client")] h264_decoder
    #[cfg(feature = "client")] av1_decoder
    #[cfg(feature = "client")] drawn_picture
    #[cfg(feature = "client")] client_files
    #[cfg(feature = "client")] handover
    #[cfg(feature = "client")] download_name
    #[cfg(feature = "client")] message_links
}

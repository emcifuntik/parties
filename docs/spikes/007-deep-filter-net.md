# Spike 007: DeepFilterNet3 against RNNoise, for typing

**Date:** 2026-12-24  
**Question:** does DeepFilterNet3, run in Rust one block at a time, take typing out of a microphone clearly better than RNNoise
does, for less than 3 ms of every 10 ms (99th percentile), and can the gate stay shut on typing with it?  
**Verdict:** confirmed for computed typing — it leaves 14 to 27 dB less of it between the words than RNNoise; a block took
0.7 to 0.9 ms (median) and 1.3 to 2.1 ms (99th percentile) at the pace of a call. At the threshold of a new client (-54 dB)
a gate that also asks for speech opened in none of 1536 bouts of typing after quiet, in 9 of 1152 runs a second after speech, all
in an echoing room, and in 6 of 768 bouts beside a loud fan. Spoken, foreign, short and shouted words kept their starts, but for
one or two under a loud fan. **Whispering in a quiet room does not work: a fifth to a third of it is not sent, and
more at a threshold above that of a new client.** No real keyboard and
no real person was heard, and nobody listened. The client grows by 36 MB.

## Setup

| Component | Version / build |
|---|---|
| Commit of Parties | `e9275d9` with this change on top |
| Rust toolchain | rustc 1.97.1, release profile |
| Key crates | `tract-onnx` and `tract-pulse` 0.23.12, `realfft` 3.5.1, `nnnoiseless` 0.5.2 |
| Model | DeepFilterNet3 from the project's repository, commit `84d57ec2c08fe08e68a13fb32a58cd7092060a0f`, archive SHA-256 `c94d91f70911001c946e0fabb4aa9adc37045f45a03b56008cb0c8244cb63616` |
| Operating system | Windows 11 Pro, build 26300 |
| GPU, driver | not used |
| Devices (kind, not name) | none; processor AMD Ryzen 9 7950X. Other builds ran on the machine during most runs |

## What was done

The first version of this report called -34 dB the threshold of a new client. That is the one of a new `VoiceGate`; a client sets
-54 dB from its settings, 20 dB lower, and there the rule of that version let typing after speech through in 72 of 216 runs
(found in review, reproduced here). The rule was replaced and everything about the gate measured anew.

**Speech** came from the two voices Windows brings for English (Microsoft David and Zira Desktop), written to files, never
played: 28 s each, 48 kHz, the active level at -19 dB, with silence of plain zeros between the sentences. The voices hold
little above 8 to 11 kHz.

**Typing is computed, not recorded** (`examples/noise_trial/signals.rs`): three struck resonators for the finger on the cap, a
thump and more clicks for the cap on the plate, a weaker return, 90 to 260 ms between keys. The level is that of the loudest
10 ms. The fan (hum with filtered noise) and the hiss are computed as well. "Echo 0.4 s" is the same typing in a computed room
whose sound takes 0.4 s to fall by 60 dB.

**Voices that a judge might shut out** are made from the same speech (`examples/noise_trial/voices.rs`): whispering (the filter of
the mouth with breath through it instead of the voice), shouting (a third higher, 18 dB louder, clipped at full scale), a voice 15 dB
lower; and laughter from nothing. "Foreign" are the two voices reading Russian, German and Spanish in English
letters, "short" sixteen single words such as "no", "stop", "fish". None of it is a recording of a person.

```powershell
Add-Type -AssemblyName System.Speech
$synth = New-Object System.Speech.Synthesis.SpeechSynthesizer
$format = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(48000, 'Sixteen', 'Mono')
$synth.SelectVoice('Microsoft David Desktop')      # and Zira
$synth.SetOutputToWaveFile('voice0.wav', $format)  # four lines of small talk, 900 ms between sentences
```

```powershell
cargo run --release -p parties-audio --example noise_trial -- voice0.wav voice1.wav \
    --also foreign0.wav foreign1.wav short0.wav short1.wav        # with --gate only the tables of the gate
```

With `--draw 1` to `--draw 4` the noises, rooms and breaths are others, with `--threshold -54` only that threshold is tried. One
such run takes three to five minutes of a whole processor. The memory comes from two programs of ten lines, not committed, that hold a
`CaptureChain` of before and of now and give it a block every 10 ms.

Failed or given up on the way:

- The network's signal-to-noise ratio as the only judge of speech, for two blocks in a row. It looked perfect while each
  run began with typing. After quiet, as in a room where somebody listens and then types, it opened up to once a bout.
- Both judges for two blocks, or the network alone for six: the rule of the first version. See above.
- The energy that is left after cleaning, for so and so long: in a dry room typing is over -54 dB for at most 8 blocks, but in
  the echoing one for up to 51. What tells the two apart is that a voice stays near its loudest and a key does not.
- Longer proofs beside the rule (20 to 40 blocks, less strict on the level) for whispering: at most 2 % more of it was sent,
  and some let typing through again.
- What the network has to leave of a block, 15 dB below what came instead of 20: on the same two draws 0 to 4 % more of the
  whispering in quiet rooms was lost, and 0 to 5 % more beside typing. It let through 2 instead of 3 of 576 runs of typing after
  speech and none instead of 4 of 384 bouts beside a loud fan. Going by the sound before suppression, 25 dB, or six
  held blocks instead of seven let typing through again (tried in review, not here).
- Telling the network that everything is 1.7, 3.3, 5 or 10 times louder: no factor was better for whispering at every
  level and in every room.
- RNNoise's probability on the cleaned sound: up to 100 ms late at the start of a word.
- `lto = "thin"` and `lto = "fat"` against the size of the program: both made it slightly larger.
  With `opt-level = "s"` on top it was 27.3 MB instead of 38.4; what that costs in time was **not measured**, and it is not used.

## Findings

1. **Observed:** the port does what the network is known for: hiss 33 to 37 dB down between the words, clean speech back at 35
   to 36 dB SI-SDR (36 to 40 dB in a room with some noise instead of zeros). RNNoise returns clean speech at 10 to 12 dB. That it
   equals the original sample by sample was **not checked**: the original was not run.
2. **Observed:** typing between the words is 25 to 38 dB down, with RNNoise 8 to 11. Under the words DeepFilterNet3 takes 5 to
   18 dB, RNNoise 3 to 6.
3. **Observed:** where typing is quiet against the voice, the words are nearer to clean **without** any suppression: SI-SDR 19 dB
   untouched and 14 cleaned for voice 1 at -20 dB. What the network takes away there is also some voice.
4. **Observed:** the computed fan is the one noise RNNoise removes better between the words: 29 to 32 dB against 18 to 24. It
   harms the words more (SI-SDR 9 to 11 against 17 to 18, untouched 16).
5. **Observed:** the network depends on the level. Speech at -52 dB over a room of -80 dB was never judged speech.
   Told that everything is three times louder (its answers are factors, so the sound is not touched) it was 100 %, and a quiet room
   became 25 to 27 dB quieter instead of 11. Ten and thirty times cost quality on loud voices.
6. **Observed:** plain zeros sink into its running means; typing after them was judged speech in 831 of 6000 blocks at
   -30 dB. With the means held still during zeros: none.
7. **Observed:** the first keys after quiet stand out for the network for up to five blocks. RNNoise hears no voice in them,
   but it is late under a fan and for short words, and deaf for whispering. So either is not enough alone. The rule
   (`parties_audio::denoise::judge`) lets in what both hear for four blocks, and what stays within 7 dB of its loudest in seven of
   twelve blocks.
8. **Observed:** the network takes whispering in a quiet room for noise, for whole sentences at a time, and for speech when a
   fan runs. Of what it leaves then single blocks are over the threshold. A gate without a judge would be held open
   by those for all but 7 to 12 %, and send what is left of the whisper; before, with RNNoise, all of it was heard.
9. **Observed:** `tract` allocates 260 times for each block and frees as often, the same every time (`tests/no_alloc.rs`). The rest of
   the chain allocates nothing.
10. **Observed:** a block costs about twice as much at the pace of a call as in a loop. That the processor's clock and caches are the
    reason is **assumed**.

## Measurements

Delay: RNNoise 480 samples (10 ms), DeepFilterNet3 1440 (30 ms), found by correlation.

| Voice, noise | Noise left between words, dB: RNNoise / DeepFilterNet3 | Under words, dB: RNNoise / DeepFilterNet3 | SI-SDR of the words, dB: untouched / RNNoise / DeepFilterNet3 |
|---|---|---|---|
| 0, none | – | – | – / 12.3 / 34.9 |
| 1, none | – | – | – / 10.0 / 36.4 |
| 0, typing -40 dB | -8.0 / -31.3 | -2.7 / -4.6 | 39.2 / 12.2 / 33.5 |
| 1, typing -40 dB | -8.2 / -28.7 | -3.6 / -4.5 | 38.5 / 10.0 / 20.2 |
| 0, typing -30 dB | -8.2 / -27.7 | -3.8 / -5.8 | 29.1 / 12.2 / 26.7 |
| 1, typing -30 dB | -8.8 / -25.0 | -5.1 / -7.6 | 29.0 / 9.9 / 17.6 |
| 0, typing -20 dB | -7.8 / -34.3 | -5.0 / -9.9 | 19.5 / 11.8 / 19.6 |
| 1, typing -20 dB | -8.8 / -34.1 | -5.7 / -13.1 | 19.1 / 9.7 / 14.0 |
| 0, typing -10 dB | -10.8 / -37.9 | -5.7 / -16.5 | 9.2 / 9.3 / 14.6 |
| 1, typing -10 dB | -8.7 / -33.9 | -6.3 / -18.2 | 8.0 / 7.6 / 11.1 |
| 0, fan -35 dB | -32.0 / -17.7 | -4.9 / -5.8 | 16.1 / 10.8 / 17.9 |
| 1, fan -35 dB | -28.7 / -24.4 | -5.8 / -9.6 | 16.0 / 9.2 / 16.6 |
| 0, hiss -30 dB | -24.0 / -33.9 | -16.6 / -20.0 | 11.1 / 11.1 / 19.9 |
| 1, hiss -30 dB | -36.1 / -37.2 | -17.1 / -22.0 | 11.0 / 9.4 / 18.1 |

The same input gives the same numbers in every run.

**The gate**, through the capture chain. "Before" is RNNoise and the level alone. -54 dB is the threshold of a new client. The
numbers of the rule were chosen on other seeds than these, but on the same voices. At -54 dB there are four draws of
the noises, rooms and breaths, at the other two thresholds one.

| Typing, times it was sent | -54 dB: before / now | -45 dB: before / now | -34 dB: before / now |
|---|---|---|---|
| After 2.5 s of quiet, dry room | 753 / 0 of 768 | 171 / 0 of 192 | 123 / 0 of 192 |
| After 2.5 s of quiet, echo 0.4 s | 727 / 0 of 768 | 161 / 0 of 192 | 104 / 0 of 192 |
| Beside a fan at -45 dB, both rooms | 292 / 0 of 768 | 67 / 0 of 192 | 51 / 0 of 192 |
| Beside a fan at -35 dB, both rooms | 182 / 6 of 768 | 43 / 3 of 192 | 36 / 0 of 192 |
| A second after speech, dry room | 576 / 0 of 576 | 144 / 0 of 144 | 110 / 0 of 144 |
| A second after speech, echo 0.4 s | 576 / 9 of 576 | 144 / 2 of 144 | 97 / 0 of 144 |

After quiet and beside a fan these are bouts of 2.5 s, typing at -40 to -10 dB; the quiet rooms are of -60 and -80 dB. Each of
the six opened the gate once, for about half a second, at every level of the typing but -20 dB. The fan alone never opened it: 32
minutes of the quieter one, 20 of the louder. After speech these are runs of 5 s, typing at -30, -20 and -10 dB after a loud voice and one 20 dB lower. Of
the nine, one came after the loud voice and one was typing at -20 dB. That is so in these runs: another draw may have it
otherwise.

With automatic gain the numbers of "now" were the same, but at -34 dB, where 2 runs after speech were sent; "before" was not
measured with it.

Words at -54 dB: the share of their blocks over the threshold that was not sent, and of the words those that start late, which
means that their first block over the threshold is missing. The range over the four draws.

| Voice, words | Around it | Not sent: before / now | Start late: before / now | The latest now |
|---|---|---|---|---|
| Normal, 28 | quiet | 0.07 to 0.10 % / 0 | 2 to 3 / 0 | – |
| Normal, 28 | typing at -30 and -20 dB | 0 to 0.44 / 0 to 0.10 % | 0 to 4 / 0 to 1 | 30 ms |
| Normal, 28 | fan at -45 dB | 0.51 to 0.81 % / 0 | 11 to 12 / 0 | – |
| Normal, 28 | fan at -35 dB | 1.96 to 2.20 / 0.10 to 0.14 % | 18 to 20 / 1 to 2 | 40 ms |
| 15 dB lower, 28 | quiet, typing | 0 to 0.15 % / 0 | 0 to 2 / 0 | – |
| 15 dB lower, 28 | fan at -45 and -35 dB | 1.23 to 1.96 / 0 to 0.04 % | 14 to 18 / 0 to 1 | 10 ms |
| Foreign, 28 | all six | 0 to 0.96 % / 0 | 0 to 17 / 0 | – |
| Short words, 32 | quiet, typing, fan at -45 dB | 0 to 1.52 % / 0 | 0 to 14 / 0 | – |
| Short words, 32 | fan at -35 dB | 4.81 to 5.45 / 0 to 0.32 % | 20 to 23 / 0 to 1 | 40 ms |
| Shouted and clipped, 16 | all six | 0 to 0.41 % / 0 | 0 to 7 / 0 | – |
| Laughter, some 24 bouts | quiet | 0 to 0.14 % / 0 | 0 to 3 / 0 | – |
| Laughter, some 24 bouts | typing, fan | 0 to 2.30 / 0 to 0.92 % | 0 to 25 / 0 to 14 | 30 ms |
| **Whispered, 28** | quiet of -80 and -60 dB | 0 to 0.29 / **21 to 33 %** | 0 to 3 / 10 to 16 | over 1 s |
| **Whispered, 28** | typing at -30 and -20 dB | 0.11 to 0.64 / **20 to 25 %** | 1 to 4 / 10 to 15 | over 1 s |
| Whispered, 28 | fan at -45 and -35 dB | 0.57 to 1.50 / 0.25 to 2.10 % | 9 to 15 / 1 to 7 | 160 ms |

At -45 and -34 dB the words are as good, but for the lower voice under the loud fan at -34 dB (2.02 % not sent and three words
late, one by 640 ms; before 4.29 % and 700 ms). Whispering is worse: in quiet rooms 32 and 37 % are not sent at -45 dB, 40 and
47 % at -34 dB; most of the latter the network has taken away already. With the rule of the first version 94 to 98 % of the whispering
at -54 dB was not sent (measured in review, with another whisper).

Opening later than the word begins is made up for by sending what came before: 9 blocks (90 ms) in half of the cases, 11 in nine of
ten, 14 at most. So much later the listener hears the words until the next pause.

**Time for a block of 10 ms**, ms. The range over the runs.

| What | Median | 99 % | Worst | How often measured |
|---|---|---|---|---|
| DeepFilterNet3, a block every 10 ms, machine busy | 0.74 to 0.89 | 1.31 to 2.07 | 2.4 to 8.0 | 2 runs of 15 s |
| DeepFilterNet3, at once, machine nearly quiet | 0.23 to 0.26 | 0.46 to 0.62 | 0.83 to 1.35 | 6 passes of 28 s |
| DeepFilterNet3, at once, machine busy | 0.24 to 0.46 | 0.80 to 2.42 | 2.3 to 11.2 | 6 passes |
| RNNoise, a block every 10 ms, machine busy | 0.05 to 0.06 | 0.08 to 0.21 | 0.26 to 0.46 | 2 runs of 15 s |
| RNNoise, at once | 0.03 to 0.04 | 0.04 to 0.06 | 0.04 to 1.27 | 12 passes |

These are of the suppressors alone. The chain now runs both, so the times add up.

Among earlier passes, two under heavy builds had a 99th percentile of 5.3 and 7.3 ms.

| What | Before | Now | How often measured |
|---|---|---|---|
| The client, `parties.exe`, release build for Windows | 54.9 MB | 90.9 MB, of which the model is 8.6 | once each |
| `partiesctl.exe`, which links the engine without the feature `denoise` | 16.5 MB | 16.6 MB, without the network | once each |
| `parties-server.exe` | 9.1 MB | 9.1 MB | once each |
| Private memory of a program with the capture chain alone | 0.8 MB | 12.8 MB | 2 runs each, the same |
| Reading and building the network once (it is built twice, and tried for 50 blocks) | – | 51 to 88 ms | 6 or more runs, release build |

## Trial on a real machine

| Check | Result | Notes |
|---|---|---|
| Whispering, laughing, shouting and singing people, instruments | not checked | computed voices only; the review heard computed plucked chords not being sent at all |
| Real typing beside a real voice | not checked | needs the owner's word: it opens a microphone |
| How a cleaned voice sounds | not checked | nobody listened |
| Laptops and phones | not checked | whether the network fits there is unknown; the chain falls back to the plain microphone when it does not, which was tried with a stand-in that sleeps |
| Linux, macOS, Android, iOS | not checked | neither built nor run |

Pictures: none.

## Issues observed

- The machine was seldom quiet. The passes "nearly quiet" ran while no compiler was seen in the list of processes before them.
- Speech made by a machine is cleaner and more even than people. The numbers of the judge rest on two such voices.
- The first run of the new rule let typing through that the search had not: RNNoise was asked only about blocks the network had
  found a voice in, and so lost its memory. It hears every block now. The tables are from after that.

## What this settles

- Section of the documents or open decision affected: D-47 and Q19 of [12](../architecture/12-decisions.md); sections 4 and 9 of
  [08](../architecture/08-client-design.md); section 4 of [02](../architecture/02-target-architecture.md).
- Does the result contradict a document? yes — two budgets of 08 section 9: idle processor time in a voice room, and no
  allocations per frame. Both are said there now.
- The owner accepted the 36 MB on 2026-12-24.
- Next step: a trial with a real keyboard. A small runtime for the few kinds of operation this
  one network has would take away most of the size, the allocations and the 35 crates; it is not written.

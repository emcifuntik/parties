//! The network of DeepFilterNet3, run by `tract` one frame at a time.
//!
//! The model is three ONNX files (`model/deepfilternet3`): an encoder, a
//! decoder of the gains per ERB band and a decoder of the filter for the
//! low bins. As exported they take a whole sequence; `tract-pulse` turns each
//! into a model that takes one frame and keeps what it needs of the past.

use tract_onnx::prelude::*;
use tract_onnx::tract_core::internal::{TractErrorContext, bail, ensure};
use tract_pulse::internal::{PulsedModel, PulsedModelExt};

use super::features::{COMPLEX_BINS, ERB_BANDS};
use super::filter::ORDER;

/// The values of the filter: a complex factor per bin and tap.
pub const COEFFICIENTS: usize = COMPLEX_BINS * ORDER * 2;

const ENCODER: &[u8] = include_bytes!("../../model/deepfilternet3/enc.onnx");
const ERB_DECODER: &[u8] = include_bytes!("../../model/deepfilternet3/erb_dec.onnx");
const FILTER_DECODER: &[u8] = include_bytes!("../../model/deepfilternet3/df_dec.onnx");

type State = TypedSimpleState;

/// What the network says of one frame, borrowed from the last run.
pub struct Verdict<'a> {
    /// The signal-to-noise ratio of the frame as the network judges it, in
    /// dB, between -15 and 35.
    pub local_snr_db: f32,
    /// The gain of each ERB band, between 0 and 1.
    pub gains: &'a [f32; ERB_BANDS],
    /// The filter of each low bin: for bin `b` and tap `k` (the oldest frame
    /// first) the real and imaginary part at `(b * ORDER + k) * 2`.
    pub coefficients: &'a [f32],
}

/// The three models and the values of their last run.
pub struct Network {
    encoder: State,
    erb_decoder: State,
    filter_decoder: State,
    gains: [f32; ERB_BANDS],
    coefficients: Vec<f32>,
}

impl Network {
    /// Reads and optimizes the models: some 0.1 s in a release build.
    pub fn new() -> TractResult<Self> {
        Ok(Self {
            encoder: load(
                ENCODER,
                &[&[1, 1, -1, 32], &[1, 2, -1, 96]],
                &["e0", "e1", "e2", "e3", "emb", "c0", "lsnr"],
            )?,
            erb_decoder: load(
                ERB_DECODER,
                &[
                    &[1, -1, 512],
                    &[1, 64, -1, 8],
                    &[1, 64, -1, 8],
                    &[1, 64, -1, 16],
                    &[1, 64, -1, 32],
                ],
                &["m"],
            )?,
            filter_decoder: load(
                FILTER_DECODER,
                &[&[1, -1, 512], &[1, 64, -1, 96]],
                &["coefs"],
            )?,
            gains: [0.0; ERB_BANDS],
            coefficients: vec![0.0; COEFFICIENTS],
        })
    }

    /// Runs one frame. `complex` holds the real parts of the low bins and
    /// then their imaginary parts.
    pub fn run(
        &mut self,
        erb: &[f32; ERB_BANDS],
        complex: &[f32; COMPLEX_BINS * 2],
    ) -> TractResult<Verdict<'_>> {
        let erb = Tensor::from_shape(&[1, 1, 1, ERB_BANDS], erb)?;
        let complex = Tensor::from_shape(&[1, 2, 1, COMPLEX_BINS], complex)?;
        let encoded = self
            .encoder
            .run(tvec!(erb.into_tvalue(), complex.into_tvalue()))?;
        let [e0, e1, e2, e3, embedding, c0, local_snr] = &encoded[..] else {
            bail!("the encoder has {} outputs", encoded.len());
        };
        let local_snr_db = local_snr.try_as_plain_ram()?.as_slice::<f32>()?[0];
        let gains = self.erb_decoder.run(tvec!(
            embedding.clone(),
            e3.clone(),
            e2.clone(),
            e1.clone(),
            e0.clone()
        ))?;
        self.gains
            .copy_from_slice(gains[0].try_as_plain_ram()?.as_slice::<f32>()?);
        let filter = self
            .filter_decoder
            .run(tvec!(embedding.clone(), c0.clone()))?;
        self.coefficients
            .copy_from_slice(filter[0].try_as_plain_ram()?.as_slice::<f32>()?);
        Ok(Verdict {
            local_snr_db,
            gains: &self.gains,
            coefficients: &self.coefficients,
        })
    }
}

/// Reads one model and makes it take a single frame. In the shapes of its
/// inputs -1 stands for time.
fn load(bytes: &[u8], inputs: &[&[i64]], outputs: &[&str]) -> TractResult<State> {
    let mut model = tract_onnx::onnx().model_for_read(&mut &*bytes)?;
    let time = model.symbols.sym("S");
    for (index, shape) in inputs.iter().enumerate() {
        let shape: TVec<TDim> = shape
            .iter()
            .map(|&dim| if dim < 0 { time.to_dim() } else { dim.to_dim() })
            .collect();
        model.set_input_fact(index, InferenceFact::dt_shape(f32::datum_type(), shape))?;
    }
    model.select_outputs_by_name(outputs)?;
    let model = model.into_typed()?.into_decluttered()?;
    let pulsed = PulsedModel::new(&model, time, &1.to_dim())?.into_typed()?;
    let delays = pulsed.properties.get("pulse.delay").context("no delay")?;
    let delays = delays.try_as_plain_ram()?.as_slice::<i64>()?;
    ensure!(
        delays.iter().all(|&delay| delay == 0),
        "the outputs are late by {delays:?} frames"
    );
    pulsed.into_optimized()?.into_runnable()?.spawn()
}

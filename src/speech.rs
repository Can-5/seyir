//! Speech recognition on this computer.

use crate::video::{self, Line};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::Mutex;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

const FILE: &str = "ggml-small-q5_1.bin";
const SHA: &str = "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb";
const MOST: u64 = 400 << 20;

/// Keeps the model in memory between calls.
#[derive(Default)]
pub struct Ears(Mutex<Option<WhisperContext>>);

impl Ears {
    pub fn hear(&self, sound: Vec<f32>, start: f64, language: Option<&str>) -> Result<Vec<Line>> {
        if let Some(l) = language {
            ensure!(whisper_rs::get_lang_id(l).is_some(), "unknown language \"{l}\"");
        }
        let mut slot = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            whisper_rs::install_logging_hooks();
            let model = model()?;
            *slot = Some(WhisperContext::new_with_params(&model, WhisperContextParameters::default())?);
        }
        let context = slot.as_ref().context("no speech model")?;
        let mut p = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        p.set_language(Some(language.unwrap_or("auto")));
        let threads = std::thread::available_parallelism().map_or(4, |n| (n.get() / 2).clamp(2, 8));
        p.set_n_threads(threads as i32);
        p.set_no_context(true);
        p.set_suppress_nst(true);
        p.set_print_progress(false);
        p.set_print_realtime(false);
        p.set_print_special(false);
        p.set_print_timestamps(false);
        let mut state = context.create_state()?;
        state.full(p, &sound)?;
        Ok(state
            .as_iter()
            .filter(|s| s.no_speech_probability() < 0.8)
            .map(|s| Line {
                from: start + s.start_timestamp() as f64 / 100.,
                to: start + s.end_timestamp() as f64 / 100.,
                text: s.to_str_lossy().map(|t| t.trim().to_owned()).unwrap_or_default(),
            })
            .filter(|l| !l.text.is_empty())
            .collect())
    }
}

/// Fetches the speech model (190 MB) once and checks that it is the expected file.
fn model() -> Result<PathBuf> {
    let path = video::cache()?.join(FILE);
    if path.exists() {
        return Ok(path);
    }
    let mut from = ureq::get(format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/{FILE}"))
        .call()
        .context("the speech model could not be fetched")?
        .into_body()
        .into_reader()
        .take(MOST);
    let mut part = tempfile::NamedTempFile::new_in(video::cache()?)?;
    let (mut hash, mut buffer) = (Sha256::new(), vec![0u8; 1 << 17]);
    loop {
        let n = from.read(&mut buffer).context("the speech model came only in part")?;
        if n == 0 {
            break;
        }
        part.write_all(&buffer[..n])?;
        hash.update(&buffer[..n]);
    }
    let sha: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    ensure!(sha == SHA, "the fetched speech model is not the expected file");
    part.as_file().sync_all()?;
    part.persist(&path)?;
    Ok(path)
}

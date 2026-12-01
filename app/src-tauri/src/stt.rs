//! Speaking instead of typing in the chat box, all on this computer: the microphone through cpal, whisper.cpp
//! (whisper-rs) on a multilingual model fetched once into the per-user app data dir. The audio stays in memory and is
//! dropped after transcribing; only the model download reaches the internet. Errors are short codes the page words.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager};

// whisper.cpp's own model host (its models/download-ggml-model.sh); base, multilingual, 5-bit: 59.7 MB.
const MODEL_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base-q5_1.bin";
const MODEL_FILE: &str = "ggml-base-q5_1.bin";
const MODEL_SHA256: &str = "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898";
/// whisper.cpp takes 16 kHz mono f32.
const RATE: u32 = 16_000;
const MAX_SECS: u64 = 60;
/// The languages the app speaks: whisper transcribes in whichever of them was spoken, never translating.
const LANGS: [&str; 4] = ["en", "it", "de", "ru"];

/// x86_64: GGML_NATIVE=OFF (.cargo/config.toml) builds ggml with SSE4.2, AVX, AVX2, BMI2, FMA and F16C on (its
/// CMakeLists.txt: INS_ENB is ON when native is OFF by choice; MSVC's /arch:AVX2 implies FMA and F16C). Whisper on a
/// CPU without one of them dies of an illegal instruction, so the mic button stays hidden there. Arm: always.
// shortcut: assumes the default build (not cross-compiled, no SOURCE_DATE_EPOCH, which turn INS_ENB off); recheck on a ggml update.
fn available(arch: &str, has: &[bool]) -> bool {
    arch != "x86_64" || has.iter().all(|h| *h)
}

#[cfg(target_arch = "x86_64")]
fn cpu_has() -> Vec<bool> {
    vec![
        is_x86_feature_detected!("sse4.2"),
        is_x86_feature_detected!("avx"),
        is_x86_feature_detected!("avx2"),
        is_x86_feature_detected!("bmi2"),
        is_x86_feature_detected!("fma"),
        is_x86_feature_detected!("f16c"),
    ]
}

#[cfg(not(target_arch = "x86_64"))]
fn cpu_has() -> Vec<bool> {
    vec![]
}

/// Whether this CPU can run whisper.cpp: the page shows the mic button only then. Runs no ggml code.
#[tauri::command]
pub fn stt_available() -> bool {
    available(std::env::consts::ARCH, &cpu_has())
}

struct Recording {
    stop: mpsc::Sender<()>,
    thread: JoinHandle<Result<Vec<f32>, String>>,
}
static REC: Mutex<Option<Recording>> = Mutex::new(None);

fn model_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app.path().app_data_dir().map_err(|e| e.to_string())?.join("models").join(MODEL_FILE))
}

/// Makes sure the model is on disk, downloading it the first time; `on_progress` gets `{done, total}` bytes.
#[tauri::command]
pub async fn stt_model(app: AppHandle, on_progress: Channel<Value>) -> Result<(), String> {
    if !stt_available() {
        return Err("failed".into());
    }
    let path = model_path(&app)?;
    if path.exists() {
        return Ok(()); // only ever renamed into place after its hash matched
    }
    tauri::async_runtime::spawn_blocking(move || download(&path, |done, total| drop(on_progress.send(json!({"done": done, "total": total})))))
        .await
        .map_err(|e| e.to_string())?
}

/// Downloads to `<name>.part`, checks the SHA-256, then renames: a cut download or a bad file never counts as the model.
fn download(path: &Path, progress: impl Fn(u64, u64)) -> Result<(), String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_per_read(Some(Duration::from_secs(30)))
        .build()
        .into();
    let resp = agent.get(MODEL_URL).call().map_err(|e| if matches!(e, ureq::Error::StatusCode(_)) { "download" } else { "offline" }.to_owned())?;
    let total = resp.body().content_length().unwrap_or(0);
    let part = path.with_extension("part");
    let res = (|| -> std::io::Result<bool> {
        std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
        let mut file = std::fs::File::create(&part)?;
        let mut body = resp.into_body().into_reader();
        let (mut buf, mut done, mut said) = (vec![0u8; 1 << 16], 0u64, 0u64);
        loop {
            let n = body.read(&mut buf)?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])?;
            done += n as u64;
            if done - said >= 1 << 20 {
                progress(done, total);
                said = done;
            }
        }
        file.sync_all()?;
        Ok(sha256_is(&part, MODEL_SHA256)? && std::fs::rename(&part, path).is_ok())
    })();
    if res.as_ref().is_ok_and(|ok| *ok) {
        return Ok(());
    }
    let _ = std::fs::remove_file(&part);
    Err("download".into())
}

fn sha256_is(path: &Path, want: &str) -> std::io::Result<bool> {
    let mut hash = Sha256::new();
    std::io::copy(&mut std::fs::File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()) == want)
}

/// Starts recording from the default microphone (stops by itself after a minute).
/// Async with the wait off the main thread: the first start can sit behind the system's microphone prompt.
#[tauri::command]
pub async fn stt_start() -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(start).await.map_err(|e| e.to_string())?
}

fn start() -> Result<(), String> {
    let mut rec = REC.lock().unwrap_or_else(|e| e.into_inner());
    if rec.is_some() {
        return Ok(());
    }
    let (stop, stopped) = mpsc::channel();
    let (ready, opened) = mpsc::channel();
    // Its own thread: a cpal Stream isn't Send on every platform.
    let thread = std::thread::spawn(move || record(stopped, ready));
    opened.recv().map_err(|_| "failed".to_owned())??;
    *rec = Some(Recording { stop, thread });
    Ok(())
}

/// Stops recording and returns `{text, lang}`: the text ("" when nothing was said) in the language spoken, one of LANGS.
/// `lang`: the app's language, only a tie-breaker for the detection.
#[tauri::command]
pub async fn stt_stop(app: AppHandle, lang: String) -> Result<Value, String> {
    let rec = REC.lock().unwrap_or_else(|e| e.into_inner()).take().ok_or("failed")?;
    if !stt_available() {
        return Err("failed".into()); // never reaches whisper.cpp on a CPU it can't run on
    }
    let model = model_path(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _ = rec.stop.send(());
        let audio = rec.thread.join().map_err(|_| "failed")??;
        let (text, lang) = transcribe(&model, &audio, &lang)?;
        Ok(json!({"text": text, "lang": lang}))
    })
    .await
    .map_err(|e| e.to_string())?
}

fn record(stopped: mpsc::Receiver<()>, ready: mpsc::Sender<Result<(), String>>) -> Result<Vec<f32>, String> {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let opened = (|| {
        let device = cpal::default_host().default_input_device().ok_or("no_mic")?;
        let conf = device.default_input_config().map_err(mic_error)?;
        let (format, config) = (conf.sample_format(), conf.config());
        let cap = (config.sample_rate as u64 * MAX_SECS) as usize;
        let stream = match format {
            cpal::SampleFormat::F32 => input::<f32>(&device, &config, buf.clone(), cap),
            cpal::SampleFormat::I16 => input::<i16>(&device, &config, buf.clone(), cap),
            cpal::SampleFormat::I32 => input::<i32>(&device, &config, buf.clone(), cap),
            cpal::SampleFormat::U16 => input::<u16>(&device, &config, buf.clone(), cap),
            _ => return Err("failed".to_owned()),
        }
        .map_err(mic_error)?;
        stream.play().map_err(mic_error)?;
        Ok((stream, config.sample_rate))
    })();
    let (stream, rate) = match opened {
        Ok(s) => s,
        Err(e) => {
            let _ = ready.send(Err(e.clone()));
            return Err(e);
        }
    };
    let _ = ready.send(Ok(()));
    let _ = stopped.recv_timeout(Duration::from_secs(MAX_SECS));
    drop(stream);
    let mono = std::mem::take(&mut *buf.lock().unwrap_or_else(|e| e.into_inner()));
    Ok(resample(&mono, rate))
}

/// A stream that mixes each frame to mono f32 into `buf`, up to `cap` frames.
fn input<T>(device: &cpal::Device, config: &cpal::StreamConfig, buf: Arc<Mutex<Vec<f32>>>, cap: usize) -> Result<cpal::Stream, cpal::Error>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    let ch = config.channels.max(1) as usize;
    let data = move |data: &[T], _: &cpal::InputCallbackInfo| {
        let mut b = buf.lock().unwrap_or_else(|e| e.into_inner());
        let room = cap.saturating_sub(b.len());
        b.extend(data.chunks(ch).take(room).map(|f| f.iter().map(|s| <f32 as cpal::FromSample<T>>::from_sample_(*s)).sum::<f32>() / ch as f32));
    };
    device.build_input_stream(config.clone(), data, |e| eprintln!("microphone: {e}"), None)
}

fn mic_error(e: cpal::Error) -> String {
    match e.kind() {
        cpal::ErrorKind::PermissionDenied => "mic_denied",
        cpal::ErrorKind::DeviceNotAvailable => "no_mic",
        _ => "failed",
    }
    .into()
}

/// Linear resampling to 16 kHz: plenty for speech.
fn resample(mono: &[f32], rate: u32) -> Vec<f32> {
    if rate == RATE || mono.is_empty() {
        return mono.to_vec();
    }
    let step = rate as f64 / RATE as f64;
    let n = (mono.len() as f64 / step) as usize;
    (0..n)
        .map(|i| {
            let x = i as f64 * step;
            let (j, f) = (x as usize, (x.fract()) as f32);
            let next = mono.get(j + 1).copied().unwrap_or(mono[j]);
            mono[j] + (next - mono[j]) * f
        })
        .collect()
}

/// The most likely of LANGS by whisper's probabilities (in LANGS order); `app` wins ties, so it stands in when detection
/// gave nothing (all zero). Not one of LANGS: English.
fn pick(probs: [f32; 4], app: &str) -> &'static str {
    let mut best = LANGS.iter().position(|l| *l == app).unwrap_or(0);
    for (i, p) in probs.iter().enumerate() {
        if *p > probs[best] {
            best = i;
        }
    }
    LANGS[best]
}

fn transcribe(model: &Path, audio: &[f32], app_lang: &str) -> Result<(String, &'static str), String> {
    // Only zeros: the system gave silence, which is what macOS does when the microphone isn't allowed (or it's muted).
    if audio.iter().all(|s| *s == 0.0) {
        return Err("mic_denied".into());
    }
    if audio.len() < RATE as usize / 4 {
        return Ok((String::new(), pick([0.0; 4], app_lang)));
    }
    whisper_rs::install_logging_hooks(); // without a log backend: whisper.cpp prints nothing
    let ctx = whisper_rs::WhisperContext::new_with_params(model, whisper_rs::WhisperContextParameters::default()).map_err(|_| {
        let _ = std::fs::remove_file(model); // unreadable: fetched again next time
        "failed".to_owned()
    })?;
    let mut state = ctx.create_state().map_err(|_| "failed")?;
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    // Whisper's language probabilities on the first 30 s window, narrowed to LANGS; a failed detection keeps app_lang.
    let probs = state.pcm_to_mel(audio, threads).and_then(|_| state.lang_detect(0, threads)).map(|(_, p)| p).unwrap_or_default();
    let lang = pick(LANGS.map(|l| whisper_rs::get_lang_id(l).and_then(|i| probs.get(i as usize).copied()).unwrap_or(0.0)), app_lang);
    let mut p = whisper_rs::FullParams::new(whisper_rs::SamplingStrategy::Greedy { best_of: 1 });
    p.set_language(Some(lang));
    p.set_translate(false);
    p.set_n_threads(threads as i32);
    p.set_no_context(true);
    p.set_suppress_nst(true);
    p.set_print_progress(false);
    p.set_print_realtime(false);
    p.set_print_special(false);
    p.set_print_timestamps(false);
    state.full(p, audio).map_err(|_| "failed")?;
    let text: String = state.as_iter().map(|s| s.to_str_lossy().map(|t| t.into_owned()).unwrap_or_default()).collect();
    let text = text.trim();
    // Silence comes back as a non-speech tag ("[BLANK_AUDIO]", "(music)"): nothing said.
    Ok((if text.starts_with(['[', '(']) && text.ends_with([']', ')']) { String::new() } else { text.to_owned() }, lang))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target").join("stt-test");
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn sha256_accepts_only_the_pinned_file() {
        let f = scratch(&format!("hash-{}", std::process::id()));
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        std::fs::write(&f, "abc").unwrap();
        let good = super::sha256_is(&f, abc).unwrap();
        std::fs::write(&f, "abd").unwrap();
        let bad = super::sha256_is(&f, abc).unwrap();
        std::fs::remove_file(&f).unwrap();
        assert!(good && !bad);
    }

    #[test]
    fn whisper_needs_the_ggml_build_cpu_features_on_x86_64() {
        assert!(super::available("x86_64", &[true; 6]));
        assert!(!super::available("x86_64", &[true, true, false, true, true, true]), "no AVX2");
        assert!(super::available("aarch64", &[]));
    }

    #[test]
    fn resamples_to_16k() {
        assert_eq!(super::resample(&vec![0.5; 48_000], 48_000).len(), 16_000);
        assert_eq!(super::resample(&[0.0, 1.0], 32_000), [0.0]);
    }

    #[test]
    fn picks_the_likeliest_of_the_four_languages() {
        assert_eq!(super::pick([0.1, 0.6, 0.2, 0.1], "en"), "it");
        assert_eq!(super::pick([0.0, 0.0, 0.0, 0.3], "de"), "ru");
        assert_eq!(super::pick([0.2, 0.2, 0.1, 0.0], "it"), "it", "a tie goes to the app's language");
        assert_eq!(super::pick([0.0; 4], "de"), "de", "no detection: the app's language");
        assert_eq!(super::pick([0.0; 4], "fr"), "en", "no detection, other app language: English");
        assert_eq!(super::pick([f32::NAN; 4], "ru"), "ru");
    }

    /// macOS: `say` speaks a sentence per language into a WAV (22.05 kHz, so resampling runs too), whisper writes it
    /// back in the language spoken whatever the app's language. A missing voice skips its language.
    /// Downloads the model (60 MB) the first time: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    #[cfg(target_os = "macos")]
    fn transcribes_speech_in_the_language_spoken() {
        let model = scratch(super::MODEL_FILE);
        if !model.exists() {
            super::download(&model, |_, _| {}).unwrap();
        }
        let voices = String::from_utf8(std::process::Command::new("say").args(["-v", "?"]).output().unwrap().stdout).unwrap();
        let cases = [
            ("Samantha", "my wifi is not working", "it", "en", "wifi"),
            ("Alice", "la mia rete wifi non funziona da stamattina", "en", "it", "funziona"),
            ("Anna", "mein WLAN funktioniert seit heute Morgen nicht mehr", "en", "de", "funktioniert"),
            ("Milena", "у меня с утра не работает интернет", "en", "ru", "интернет"),
        ];
        let mut ran = 0;
        for (voice, said, app, want, word) in cases {
            if !voices.lines().any(|l| l.split("  ").next() == Some(voice)) {
                eprintln!("{want}: no voice {voice}, skipped");
                continue;
            }
            let wav = scratch(&format!("say-{want}.wav"));
            let ok = std::process::Command::new("say").args(["-v", voice, "-o", wav.to_str().unwrap(), "--data-format=LEI16@22050", said]).status().unwrap();
            assert!(ok.success());
            let b = std::fs::read(&wav).unwrap();
            let data = b.windows(4).position(|w| w == b"data").unwrap() + 8;
            let pcm: Vec<f32> = b[data..].chunks_exact(2).map(|s| i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0).collect();
            let (text, lang) = super::transcribe(&model, &super::resample(&pcm, 22_050), app).unwrap();
            eprintln!("{want} (app {app}): {lang} {text:?}");
            assert_eq!(lang, want, "{text}");
            assert!(text.to_lowercase().replace(['-', ' '], "").contains(word), "{text}");
            ran += 1;
        }
        assert!(ran > 0, "no voice installed");
    }
}

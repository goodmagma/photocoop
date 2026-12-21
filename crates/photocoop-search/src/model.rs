//! EmbeddingGemma 2 (Google DeepMind, Apache 2.0) in two files: one looks at the picture, the
//! other makes the vector, from what the first saw or from the words of a description.

use std::fs;
use std::path::Path;
use std::sync::{Mutex, OnceLock, PoisonError};

use ort::environment::Environment;
use ort::ep;
use ort::ep::directml::PerformancePreference;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::Tensor;
use tokenizers::{EncodeOptions, Tokenizer};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::core::{PCSTR, w};

use crate::picture::PATCH_VALUES;
use crate::{Detail, Error, Picture, Result, Vector, graph};

// Tokens with a meaning of their own.
const TEXT_START: i64 = 2;
const TEXT_END: i64 = 1;
const PICTURE_START: i64 = 255_999;
const PICTURE_TOKEN: i64 = 258_880;
const PICTURE_END: i64 = 258_882;

const WEIGHTS_FOLDER: &str = "session.model_external_initializers_file_folder_path";

/// Numbers the first file gives for each token of a picture.
const FEATURES: i64 = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Device {
    /// The processor, with this many threads; 0 lets the runtime choose.
    Processor { threads: usize },
    /// The fastest graphics card. Loading fails when there is none to use.
    GraphicsCard,
}

pub struct Model {
    eye: Option<Session>,
    mind: Session,
    words: Tokenizer,
}

impl Model {
    /// Loads the files of the model from `folder`. Without `pictures` only descriptions can be
    /// read, with less memory.
    pub fn load(folder: &Path, device: Device, pictures: bool) -> Result<Model> {
        if device == Device::GraphicsCard && !has_directml() {
            return Err(Error::NoDirectMl);
        }
        let environment = environment()?;
        let open = |file: &str, sees: bool| -> Result<Session> {
            let path = folder.join(file);
            let graph = fs::read(&path).ok().and_then(|graph| match device {
                Device::Processor { .. } => graph::for_processor(&graph),
                Device::GraphicsCard if sees => graph::for_graphics_card(&graph),
                Device::GraphicsCard => Some(graph),
            });
            let graph = graph.ok_or(Error::File(path))?;
            let builder = Session::builder(environment)?
                .with_optimization_level(GraphOptimizationLevel::All)
                .map_err(ort::Error::from)?
                // Where the weights are, which the graph names without their folder.
                .with_config_entry(WEIGHTS_FOLDER, folder.to_string_lossy())
                .map_err(ort::Error::from)?;
            let mut builder = match device {
                Device::Processor { threads } => builder.with_intra_threads(threads),
                Device::GraphicsCard => builder.with_execution_providers([ep::DirectML::default()
                    .with_performance_preference(PerformancePreference::HighPerformance)
                    .build()
                    .error_on_failure()]),
            }
            .map_err(ort::Error::from)?;
            Ok(builder.commit_from_memory(&graph)?)
        };
        let words = tokenizers::from_file(folder.join("tokenizer.json"))
            .map_err(|e| Error::Tokenizer(e.to_string()))?;
        let eye = if pictures { Some(open("vision_encoder_quantized.onnx", true)?) } else { None };
        Ok(Model { eye, mind: open("model_quantized.onnx", false)?, words })
    }

    /// The vector of a picture.
    pub fn picture(&mut self, picture: &Picture, detail: Detail) -> Result<Vector> {
        let patches = picture.patches(detail)?;
        let eye = self.eye.as_mut().ok_or(Error::Answer)?;
        let count = patches.count as i64;
        let seen = eye.run(ort::inputs![
            "pixel_values" => Tensor::from_array(([1, count, PATCH_VALUES as i64], patches.values))?,
            "pixel_position_ids" => Tensor::from_array(([1, count, 2], patches.positions))?,
        ])?;
        let (_, features) = seen[0].try_extract_tensor::<f32>()?;
        if features.len() as i64 != patches.tokens as i64 * FEATURES {
            return Err(Error::Answer);
        }
        let mut tokens = vec![TEXT_START, PICTURE_START];
        tokens.extend(std::iter::repeat_n(PICTURE_TOKEN, patches.tokens));
        tokens.extend([PICTURE_END, TEXT_END]);
        vector(&mut self.mind, tokens, features.to_vec())
    }

    /// The vector of a description, in any of the languages the model knows.
    ///
    /// Its authors put some words before a question to find texts. To find pictures it goes
    /// as it is: in our trials the right ones came a little higher.
    pub fn description(&mut self, text: &str) -> Result<Vector> {
        self.text(text)
    }

    fn text(&mut self, text: &str) -> Result<Vector> {
        let encoded = self
            .words
            .encode(text, &EncodeOptions::default())
            .wait()
            .map_err(|e| Error::Tokenizer(e.to_string()))?;
        let tokens = encoded.first().ok_or(Error::Answer)?.ids().iter().map(|id| i64::from(*id)).collect();
        vector(&mut self.mind, tokens, Vec::new())
    }
}

/// Whether DirectML can be loaded. The runtime takes it for granted, and a program that loads it
/// late ends there when it is missing.
fn has_directml() -> bool {
    // SAFETY: a library of Windows, or the one shipped with the runtime, both next to the
    // program or in the folder of the system. It stays loaded: the runtime uses it.
    unsafe {
        // The runtime asks for this function by its number.
        LoadLibraryW(w!("DirectML.dll")).is_ok_and(|dll| GetProcAddress(dll, PCSTR(2 as *const u8)).is_some())
    }
}

/// The runtime, started once for the whole program.
fn environment() -> Result<&'static Environment> {
    static ENVIRONMENT: OnceLock<Environment> = OnceLock::new();
    static STARTING: Mutex<()> = Mutex::new(());
    let _one_at_a_time = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(environment) = ENVIRONMENT.get() {
        return Ok(environment);
    }
    // The runtime can report its use to its makers: PhotoCoop has no telemetry of any kind.
    let started = ort::init().with_telemetry(false).build()?;
    Ok(ENVIRONMENT.get_or_init(|| started))
}

fn vector(mind: &mut Session, tokens: Vec<i64>, features: Vec<f32>) -> Result<Vector> {
    let length = tokens.len() as i64;
    let none = || Tensor::from_array(([0, FEATURES], Vec::<f32>::new()));
    let answer = mind.run(ort::inputs![
        "input_ids" => Tensor::from_array(([1, length], tokens))?,
        "attention_mask" => Tensor::from_array(([1, length], vec![1i64; length as usize]))?,
        "image_features" => Tensor::from_array(([features.len() as i64 / FEATURES, FEATURES], features))?,
        "video_features" => none()?,
        "audio_features" => none()?,
    ])?;
    let (_, values) = answer["sentence_embedding"].try_extract_tensor::<f32>()?;
    if values.is_empty() || values.iter().any(|v| !v.is_finite()) {
        return Err(Error::Answer);
    }
    Ok(values.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the model's authors put before the words someone looks for.
    const QUERY: &str = "task: search result | query: ";
    use crate::likeness;

    /// With the files of the model in `PHOTOCOOP_SEARCH_MODEL`:
    /// `cargo test --release -p photocoop-search -- --ignored`.
    fn model() -> Model {
        let folder = std::env::var_os("PHOTOCOOP_SEARCH_MODEL").expect("PHOTOCOOP_SEARCH_MODEL is not set");
        Model::load(Path::new(&folder), Device::Processor { threads: 0 }, true).unwrap()
    }

    #[test]
    #[ignore = "needs the files of the model"]
    fn words_give_the_numbers_their_authors_publish() {
        let mut model = model();
        let question = model.text(&format!("{QUERY}Which planet is known as the Red Planet?")).unwrap();
        assert_eq!(question.len(), 768);
        assert!((likeness(&question, &question) - 1.0).abs() < 1e-3);
        // Texts and figures of the page of the model.
        for (text, expected) in [
            ("Mars, known for its reddish appearance, is often referred to as the Red Planet.", 0.854),
            ("Saturn, famous for its rings, is sometimes mistaken for the Red Planet.", 0.783),
            ("Jupiter, the largest planet in our solar system, has a prominent red spot.", 0.752),
            ("Venus is often called Earth's twin because of its similar size and proximity.", 0.684),
        ] {
            let answer = model.text(&format!("title: none | text: {text}")).unwrap();
            let found = likeness(&question, &answer);
            println!("{found:.3} (published {expected:.3}) {text}");
            assert!((found - expected).abs() < 0.03, "{text}: {found}");
        }
    }

    #[test]
    #[ignore = "needs the files of the model"]
    fn a_picture_is_close_to_the_words_for_it() {
        let mut model = model();
        // A red disc on white.
        let rgb = (0..480 * 640)
            .flat_map(|i| {
                let (x, y) = ((i % 640) as f32 - 320.0, (i / 640) as f32 - 240.0);
                if x.hypot(y) < 150.0 { [220, 20, 20] } else { [255, 255, 255] }
            })
            .collect();
        let picture = Picture::new(640, 480, rgb).unwrap();
        let seen = model.picture(&picture, Detail::Medium).unwrap();
        let mut close = |text: &str| {
            let found = likeness(&seen, &model.description(text).unwrap());
            println!("{found:.3} {text}");
            found
        };
        let right = close("un cerchio rosso");
        for wrong in ["un quadrato verde", "un cane sulla spiaggia", "una torta di compleanno"] {
            assert!(right > close(wrong), "{wrong}");
        }
    }
}

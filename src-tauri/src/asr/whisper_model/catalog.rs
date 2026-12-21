//! Official multilingual ggml files. Each tuple is the raw Git LFS pointer's
//! byte count and SHA-256 (not the Xet object ID) at this immutable revision.
//! https://huggingface.co/ggerganov/whisper.cpp/tree/5359861c739e955e79d9a303bcbc70fb988958b1
use std::path::{Path, PathBuf};

const REVISION: &str = "5359861c739e955e79d9a303bcbc70fb988958b1";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WhisperModel {
    Tiny,
    #[default]
    Base,
    Small,
    Medium,
    LargeV3Turbo,
}

pub const ALL: &[WhisperModel] = &[
    WhisperModel::Tiny,
    WhisperModel::Base,
    WhisperModel::Small,
    WhisperModel::Medium,
    WhisperModel::LargeV3Turbo,
];

impl WhisperModel {
    const fn entry(self) -> (&'static str, u64, &'static str) {
        match self {
            Self::Tiny => (
                "ggml-tiny.bin",
                77_691_713,
                "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21",
            ),
            Self::Base => (
                "ggml-base.bin",
                147_951_465,
                "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
            ),
            Self::Small => (
                "ggml-small.bin",
                487_601_967,
                "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
            ),
            Self::Medium => (
                "ggml-medium.bin",
                1_533_763_059,
                "6c14d5adee5f86394037b4e4e8b59f1673b6cee10e3cf0b11bbdbee79c156208",
            ),
            Self::LargeV3Turbo => (
                "ggml-large-v3-turbo.bin",
                1_624_555_275,
                "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69",
            ),
        }
    }

    pub const fn file(self) -> &'static str {
        self.entry().0
    }
    pub const fn size(self) -> u64 {
        self.entry().1
    }
    pub const fn sha256(self) -> &'static str {
        self.entry().2
    }

    pub(super) fn url(self) -> String {
        format!(
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/{REVISION}/{}",
            self.file()
        )
    }

    pub fn path(self, app_data: &Path) -> PathBuf {
        super::models_dir(app_data).join(self.file())
    }

    pub(super) fn partial(self, app_data: &Path) -> PathBuf {
        super::models_dir(app_data).join(format!("{}.part", self.file()))
    }
}

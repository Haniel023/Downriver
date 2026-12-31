//! What a file name says about a file.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Category {
    Compressed,
    Documents,
    Music,
    Pictures,
    Programs,
    Video,
    Other,
}

impl Category {
    pub const ALL: [Self; 7] = [
        Self::Compressed,
        Self::Documents,
        Self::Music,
        Self::Pictures,
        Self::Programs,
        Self::Video,
        Self::Other,
    ];

    /// Also the name of its folder.
    pub fn name(self) -> &'static str {
        match self {
            Self::Compressed => "Compressed",
            Self::Documents => "Documents",
            Self::Music => "Music",
            Self::Pictures => "Pictures",
            Self::Programs => "Programs",
            Self::Video => "Video",
            Self::Other => "Other",
        }
    }

    pub fn of(filename: &str) -> Self {
        match extension(filename).as_str() {
            "zip" | "rar" | "7z" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "tar" | "iso" | "img"
            | "cab" => Self::Compressed,
            "pdf" | "doc" | "docx" | "docm" | "xls" | "xlsx" | "xlsm" | "ppt" | "pptx" | "pptm"
            | "odt" | "ods" | "odp" | "rtf" | "txt" | "md" | "csv" | "epub" | "mobi" => {
                Self::Documents
            }
            "mp3" | "m4a" | "flac" | "wav" | "ogg" | "opus" | "aac" | "wma" => Self::Music,
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "avif" | "heic" | "bmp" | "tif" | "tiff"
            | "svg" | "psd" => Self::Pictures,
            "exe" | "msi" | "msix" | "msixbundle" | "appx" | "appxbundle" | "apk" | "bat"
            | "cmd" | "ps1" | "jar" => Self::Programs,
            "mp4" | "mkv" | "webm" | "avi" | "mov" | "wmv" | "flv" | "mpg" | "mpeg" | "m4v"
            | "ts" | "ogv" | "3gp" => Self::Video,
            _ => Self::Other,
        }
    }
}

/// Why opening a file deserves a second thought.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Risk {
    /// It runs code or changes Windows when opened.
    Program,
    /// The same, behind a name like "invoice.pdf.exe".
    Disguised,
    /// An Office file that can carry macros.
    Macros,
}

impl Risk {
    pub fn of(filename: &str) -> Option<Self> {
        match extension(filename).as_str() {
            "exe" | "com" | "scr" | "pif" | "cpl" | "msi" | "msp" | "mst" | "msix"
            | "msixbundle" | "appx" | "appxbundle" | "appinstaller" | "bat" | "cmd" | "ps1"
            | "psm1" | "vb" | "vbs" | "vbe" | "js" | "jse" | "ws" | "wsf" | "wsh" | "hta"
            | "msc" | "jar" | "reg" | "inf" | "lnk" | "url" | "scf" | "chm" | "hlp" | "gadget"
            | "application" | "settingcontent-ms" | "library-ms" | "search-ms" | "xll" | "iso"
            | "img" | "vhd" | "vhdx" | "py" | "pyw" => {
                let stem = filename.rsplit_once('.').map_or("", |(stem, _)| stem);
                let harmless = [
                    Category::Documents,
                    Category::Music,
                    Category::Pictures,
                    Category::Video,
                ];
                Some(if harmless.contains(&Category::of(stem)) {
                    Self::Disguised
                } else {
                    Self::Program
                })
            }
            "docm" | "dotm" | "xlsm" | "xltm" | "xlam" | "xlsb" | "pptm" | "potm" | "ppam"
            | "ppsm" => Some(Self::Macros),
            _ => None,
        }
    }
}

fn extension(filename: &str) -> String {
    match filename.trim().rsplit_once('.') {
        Some((_, ext)) => ext.to_ascii_lowercase(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_and_judges_names() {
        assert_eq!(Category::of("Holiday.MP4"), Category::Video);
        assert_eq!(Category::of("backup.tar.gz"), Category::Compressed);
        assert_eq!(Category::of("README"), Category::Other);
        assert_eq!(Risk::of("setup.exe"), Some(Risk::Program));
        assert_eq!(Risk::of("invoice.pdf.exe"), Some(Risk::Disguised));
        assert_eq!(Risk::of("invoice.pdf      .scr"), Some(Risk::Disguised));
        assert_eq!(Risk::of("budget.xlsm"), Some(Risk::Macros));
        assert_eq!(Risk::of("photo.jpg"), None);
        assert_eq!(Risk::of("exe"), None);
    }
}

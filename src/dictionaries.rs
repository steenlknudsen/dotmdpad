//! Spelling dictionaries beyond the built-in ones: downloaded from LibreOffice's collection, or
//! installed from a file (a LibreOffice dictionary extension `.oxt`, or Hunspell `.aff` and
//! `.dic` files). They are kept, converted to UTF-8, in the data folder (`dictionaries/`).

use std::fs::{File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use spellbook::{Dictionary, ParseDictionaryErrorSource};

const RAW_BASE: &str = "https://raw.githubusercontent.com/LibreOffice/dictionaries/master/";
const PAGE_BASE: &str = "https://github.com/LibreOffice/dictionaries/tree/master/";
/// Give up on files with more broken lines than this (they are probably not dictionaries).
const MAX_BAD_LINES: usize = 50;
const MAX_DOWNLOAD: u64 = 64 * 1024 * 1024;

/// A dictionary that can be downloaded.
pub struct Download {
    /// Also the file name it is stored under.
    pub code: &'static str,
    pub name: &'static str,
    /// Path in the LibreOffice repository, without `.aff` / `.dic`.
    path: &'static str,
    /// Download size in kB (the `.aff` and `.dic` files together).
    pub size_kb: u32,
}

impl Download {
    /// The web page with the dictionary's details and licence.
    pub fn page(&self) -> String {
        let folder = self.path.rsplit_once('/').map_or("", |(dir, _)| dir);
        format!("{PAGE_BASE}{folder}")
    }
}

macro_rules! catalog {
    ($(($code:literal, $name:literal, $path:literal, $kb:literal)),* $(,)?) => {
        &[$(Download { code: $code, name: $name, path: $path, size_kb: $kb }),*]
    };
}

/// LibreOffice's dictionaries (github.com/LibreOffice/dictionaries). Thai, Lao and Tibetan are
/// left out: they don't put spaces between words, so they can't be checked word by word.
/// Mongolian, Nepali and Spanish (Uruguay) are left out because their files are inconsistent
/// (affix tables with the wrong number of rules), which the dictionary reader refuses.
pub const CATALOG: &[Download] = catalog![
    ("af_ZA", "Afrikaans", "af_ZA/af_ZA", 1191),
    ("sq_AL", "Albanian", "sq_AL/sq_AL", 2670),
    ("ar", "Arabic", "ar/ar", 7132),
    ("an_ES", "Aragonese", "an_ES/an_ES", 1062),
    ("as_IN", "Assamese", "as_IN/as_IN", 1867),
    ("be-official", "Belarusian", "be_BY/be-official", 10538),
    ("bn_BD", "Bengali", "bn_BD/bn_BD", 2307),
    ("bs_BA", "Bosnian", "bs_BA/bs_BA", 348),
    ("br_FR", "Breton", "br_FR/br_FR", 3888),
    ("bg_BG", "Bulgarian", "bg_BG/bg_BG", 1586),
    ("ca", "Catalan", "ca/dictionaries/ca", 3065),
    ("ca-valencia", "Catalan (Valencian)", "ca/dictionaries/ca-valencia", 3070),
    ("hr_HR", "Croatian", "hr_HR/hr_HR", 808),
    ("cs_CZ", "Czech", "cs_CZ/cs_CZ", 3679),
    ("da_DK", "Danish", "da_DK/da_DK", 3883),
    ("nl_NL", "Dutch", "nl_NL/nl_NL", 2475),
    ("en_AU", "English (Australia)", "en/en_AU", 544),
    ("en_CA", "English (Canada)", "en/en_CA", 541),
    ("en_ZA", "English (South Africa)", "en/en_ZA", 1017),
    ("en_GB", "English (UK)", "en/en_GB", 1244),
    ("en_US", "English (US)", "en/en_US", 541),
    ("eo", "Esperanto", "eo/eo", 387),
    ("et_EE", "Estonian", "et_EE/et_EE", 4511),
    ("fr", "French", "fr_FR/dictionaries/fr", 1402),
    ("gl_ES", "Galician", "gl/gl_ES", 9266),
    ("de_AT_frami", "German (Austria)", "de/de_AT_frami", 4275),
    ("de_DE_frami", "German (Germany)", "de/de_DE_frami", 4273),
    ("de_CH_frami", "German (Switzerland)", "de/de_CH_frami", 4274),
    ("el_GR", "Greek", "el_GR/el_GR", 9903),
    ("gug", "Guarani", "gug/gug", 33),
    ("gu_IN", "Gujarati", "gu_IN/gu_IN", 3704),
    ("he_IL", "Hebrew", "he_IL/he_IL", 7690),
    ("hi_IN", "Hindi", "hi_IN/hi_IN", 4899),
    ("hu_HU", "Hungarian", "hu_HU/hu_HU", 4006),
    ("is", "Icelandic", "is/is", 2699),
    ("id_ID", "Indonesian", "id/id_ID", 457),
    ("it_IT", "Italian", "it_IT/it_IT", 1333),
    ("kn_IN", "Kannada", "kn_IN/kn_IN", 101),
    ("ko_KR", "Korean", "ko_KR/ko_KR", 13631),
    ("ckb", "Kurdish (Central)", "ckb/dictionaries/ckb", 818),
    ("kmr_Latn", "Kurdish (Northern)", "kmr_Latn/kmr_Latn", 45),
    ("lv_LV", "Latvian", "lv_LV/lv_LV", 1929),
    ("lij_IT", "Ligurian", "lij_IT/lij_IT", 552),
    ("lt", "Lithuanian", "lt_LT/lt", 1250),
    ("mr_IN", "Marathi", "mr_IN/mr_IN", 1041),
    ("nb_NO", "Norwegian (Bokmål)", "no/nb_NO", 9134),
    ("nn_NO", "Norwegian (Nynorsk)", "no/nn_NO", 6329),
    ("oc_FR", "Occitan", "oc_FR/oc_FR", 2722),
    ("or_IN", "Odia", "or_IN/or_IN", 50),
    ("fa-IR", "Persian", "fa_IR/fa-IR", 2520),
    ("pl_PL", "Polish", "pl_PL/pl_PL", 5380),
    ("pt_BR", "Portuguese (Brazil)", "pt_BR/pt_BR", 5329),
    ("pt_PT", "Portuguese (Portugal)", "pt_PT/pt_PT", 1544),
    ("pa_IN", "Punjabi", "pa_IN/pa_IN", 38),
    ("ro_RO", "Romanian", "ro/ro_RO", 2204),
    ("ru_RU", "Russian", "ru_RU/ru_RU", 3461),
    ("sa_IN", "Sanskrit", "sa_IN/sa_IN", 15172),
    ("gd_GB", "Scottish Gaelic", "gd_GB/gd_GB", 4702),
    ("sr", "Serbian (Cyrillic)", "sr/sr", 6620),
    ("sr-Latn", "Serbian (Latin)", "sr/sr-Latn", 4396),
    ("si_LK", "Sinhala", "si_LK/si_LK", 1023),
    ("sk_SK", "Slovak", "sk_SK/sk_SK", 3503),
    ("sl_SI", "Slovenian", "sl_SI/sl_SI", 2912),
    ("es_AR", "Spanish (Argentina)", "es/es_AR", 858),
    ("es_BO", "Spanish (Bolivia)", "es/es_BO", 845),
    ("es_CL", "Spanish (Chile)", "es/es_CL", 847),
    ("es_CO", "Spanish (Colombia)", "es/es_CO", 890),
    ("es_CR", "Spanish (Costa Rica)", "es/es_CR", 843),
    ("es_CU", "Spanish (Cuba)", "es/es_CU", 844),
    ("es_DO", "Spanish (Dominican Republic)", "es/es_DO", 841),
    ("es_EC", "Spanish (Ecuador)", "es/es_EC", 843),
    ("es_SV", "Spanish (El Salvador)", "es/es_SV", 843),
    ("es_GQ", "Spanish (Equatorial Guinea)", "es/es_GQ", 983),
    ("es_GT", "Spanish (Guatemala)", "es/es_GT", 842),
    ("es_HN", "Spanish (Honduras)", "es/es_HN", 844),
    ("es_MX", "Spanish (Mexico)", "es/es_MX", 862),
    ("es_NI", "Spanish (Nicaragua)", "es/es_NI", 843),
    ("es_PA", "Spanish (Panama)", "es/es_PA", 842),
    ("es_PY", "Spanish (Paraguay)", "es/es_PY", 842),
    ("es_PE", "Spanish (Peru)", "es/es_PE", 854),
    ("es_PH", "Spanish (Philippines)", "es/es_PH", 946),
    ("es_PR", "Spanish (Puerto Rico)", "es/es_PR", 841),
    ("es_ES", "Spanish (Spain)", "es/es_ES", 864),
    ("es_US", "Spanish (US)", "es/es_US", 847),
    ("es_VE", "Spanish (Venezuela)", "es/es_VE", 844),
    ("sw_TZ", "Swahili", "sw_TZ/sw_TZ", 617),
    ("sv_FI", "Swedish (Finland)", "sv_SE/dictionaries/sv_FI", 2302),
    ("sv_SE", "Swedish (Sweden)", "sv_SE/dictionaries/sv_SE", 3864),
    ("ta_IN", "Tamil", "ta_IN/ta_IN", 2377),
    ("te_IN", "Telugu", "te_IN/te_IN", 3322),
    ("tr_TR", "Turkish", "tr_TR/tr_TR", 37520),
    ("uk_UA", "Ukrainian", "uk_UA/uk_UA", 8917),
    ("vi_VN", "Vietnamese", "vi/vi_VN", 39),
];

/// A readable name for a dictionary code (`de_DE_frami` → "German (Germany)").
pub fn name_of(code: &str) -> String {
    crate::spell::LANGUAGES
        .iter()
        .map(|l| (l.code, l.name))
        .chain(CATALOG.iter().map(|d| (d.code, d.name)))
        .find(|(c, _)| *c == code)
        .map_or_else(|| code.to_owned(), |(_, n)| n.to_owned())
}

/// The catalog entries for the system's language, best match first (`de-AT` → German
/// (Austria), then the other German ones).
pub fn for_locale(locale: &str) -> Vec<&'static Download> {
    let norm = locale.replace('-', "_").to_lowercase();
    let lang = norm.split('_').next().unwrap_or_default().to_owned();
    let mut matches: Vec<&Download> = CATALOG
        .iter()
        .filter(|d| d.code.to_lowercase().split(['_', '-']).next() == Some(lang.as_str()))
        .collect();
    matches.sort_by_key(|d| !d.code.to_lowercase().starts_with(&norm));
    matches
}

/// The folder where downloaded and installed dictionaries are kept.
#[derive(Clone)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    fn files(&self, code: &str) -> Result<(PathBuf, PathBuf), String> {
        let code = validate_code(code)?;
        Ok((self.dir.join(format!("{code}.aff")), self.dir.join(format!("{code}.dic"))))
    }

    /// Codes of the installed dictionaries, sorted by name.
    pub fn installed(&self) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return Vec::new() };
        let mut codes: Vec<String> = entries
            .flatten()
            .filter_map(|e| {
                let path = e.path();
                (path.extension()? == "aff").then(|| path.file_stem()?.to_str().map(str::to_owned))?
            })
            .filter(|code| self.files(code).is_ok_and(|(_, dic)| dic.is_file()))
            .collect();
        codes.sort_by_key(|c| name_of(c).to_lowercase());
        codes
    }

    /// The installed dictionary `code` (UTF-8 `.aff` and `.dic` text).
    pub fn read(&self, code: &str) -> Option<(String, String)> {
        let (aff, dic) = self.files(code).ok()?;
        if !aff.is_file() || !dic.is_file() {
            return None;
        }
        let _lock = lock_pair(&aff, File::lock_shared).ok()?;
        Some((std::fs::read_to_string(aff).ok()?, std::fs::read_to_string(dic).ok()?))
    }

    pub fn remove(&self, code: &str) -> io::Result<()> {
        let (aff, dic) = self.files(code).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        let _lock = lock_pair(&aff, File::lock)?;
        std::fs::remove_file(aff)?;
        std::fs::remove_file(dic)
    }

    /// Check, convert and keep a dictionary.
    pub fn install(&self, code: &str, aff: &[u8], dic: &[u8]) -> Result<(), String> {
        let (aff_path, dic_path) = self.files(code)?;
        let (aff, dic) = prepare(aff, dic)?;
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("Could not create {}: {e}", self.dir.display()))?;
        let aff = stage_write(&self.dir, &aff_path, &aff)?;
        let dic = stage_write(&self.dir, &dic_path, &dic)?;
        let _lock = lock_pair(&aff_path, File::lock).map_err(|e| format!("Could not lock dictionary {code}: {e}"))?;
        // Publish the .dic last: an initial install is only listed once both files are there.
        for (temp, path) in [(aff, aff_path), (dic, dic_path)] {
            temp.persist(&path).map_err(|e| format!("Could not save {}: {}", file_name(&path), e.error))?;
        }
        Ok(())
    }

    /// Download `entry` from LibreOffice's collection and install it.
    pub fn download(&self, entry: &Download) -> Result<(), String> {
        // The system's trusted certificates (company networks often add their own).
        let tls = ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier);
        #[cfg(windows)]
        let tls = tls.provider(ureq::tls::TlsProvider::NativeTls);
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .tls_config(tls.build())
            .timeout_global(Some(std::time::Duration::from_secs(300)))
            .build()
            .into();
        let get = |ext: &str| -> Result<Vec<u8>, String> {
            let url = format!("{RAW_BASE}{}.{ext}", entry.path);
            let mut response = agent.get(&url).call().map_err(|e| format!("Download failed: {e}"))?;
            response
                .body_mut()
                .with_config()
                .limit(MAX_DOWNLOAD)
                .read_to_vec()
                .map_err(|e| format!("Download failed: {e}"))
        };
        let aff = get("aff")?;
        let dic = get("dic")?;
        self.install(entry.code, &aff, &dic)
    }

    /// Install the dictionaries in a file: a LibreOffice dictionary extension (`.oxt`, a ZIP
    /// file), or a Hunspell `.aff` or `.dic` file with its partner next to it. Returns the
    /// codes installed.
    pub fn install_file(&self, path: &Path) -> Result<Vec<String>, String> {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_lowercase();
        match ext.as_str() {
            "aff" | "dic" => {
                let code = path.file_stem().and_then(|s| s.to_str()).ok_or("The file has no name")?.to_owned();
                let read = |ext: &str| {
                    let p = path.with_extension(ext);
                    std::fs::read(&p).map_err(|_| format!("“{}” is missing: a dictionary needs both the .aff and the .dic file", file_name(&p)))
                };
                self.install(&code, &read("aff")?, &read("dic")?)?;
                Ok(vec![code])
            }
            "oxt" | "zip" => {
                let file = std::fs::File::open(path).map_err(|e| format!("Could not open the file: {e}"))?;
                let mut zip = zip::ZipArchive::new(file).map_err(|_| "This is not a dictionary extension".to_owned())?;
                let names: Vec<String> = zip.file_names().filter_map(|n| n.ok().map(|n| n.into_owned())).collect();
                let mut installed = Vec::new();
                let mut errors = Vec::new();
                for aff_name in names.iter().filter(|n| n.to_lowercase().ends_with(".aff")) {
                    let stem = &aff_name[..aff_name.len() - 4];
                    let Some(dic_name) = names.iter().find(|n| n.len() == aff_name.len() && n.to_lowercase() == format!("{}.dic", stem.to_lowercase())) else {
                        continue;
                    };
                    if !is_safe_archive_path(aff_name) || !is_safe_archive_path(dic_name) {
                        errors.push("Invalid dictionary path in archive".to_owned());
                        continue;
                    }
                    let code = stem.rsplit(['/', '\\']).next().unwrap_or(stem).to_owned();
                    if let Err(e) = validate_code(&code) {
                        errors.push(e);
                        continue;
                    }
                    let mut read = |name: &str| -> Result<Vec<u8>, String> {
                        let mut entry = zip.by_name(name).map_err(|e| e.to_string())?;
                        let mut bytes = Vec::new();
                        let mut limited = std::io::Read::take(&mut entry, MAX_DOWNLOAD + 1);
                        std::io::Read::read_to_end(&mut limited, &mut bytes).map_err(|e| e.to_string())?;
                        if bytes.len() as u64 > MAX_DOWNLOAD {
                            return Err("Dictionary file is too large".to_owned());
                        }
                        Ok(bytes)
                    };
                    match read(aff_name).and_then(|aff| Ok((aff, read(dic_name)?))) {
                        Ok((aff, dic)) => match self.install(&code, &aff, &dic) {
                            Ok(()) => installed.push(code),
                            Err(e) => errors.push(format!("{code}: {e}")),
                        },
                        Err(e) => errors.push(format!("{code}: {e}")),
                    }
                }
                if installed.is_empty() {
                    return Err(errors.into_iter().next().unwrap_or_else(|| "No spelling dictionary found in this file".to_owned()));
                }
                Ok(installed)
            }
            _ => Err("Choose a dictionary extension (.oxt) or a Hunspell .dic or .aff file".to_owned()),
        }
    }
}

fn validate_code(code: &str) -> Result<&str, String> {
    if code.is_empty() || code.len() > 64 {
        return Err("Invalid dictionary code".to_owned());
    }
    if !code.as_bytes()[0].is_ascii_alphanumeric()
        || code.ends_with('.')
        || code.contains("..")
        || !code.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err(format!("Invalid dictionary code “{code}”"));
    }
    let base = code.split('.').next().unwrap_or(code).to_ascii_uppercase();
    let reserved = matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    );
    if reserved {
        return Err(format!("Invalid dictionary code “{code}”"));
    }
    Ok(code)
}

fn is_safe_archive_path(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['/', '\\'])
        && !name.contains(':')
        && !name.contains('\0')
        && !name.split(['/', '\\']).any(|seg| seg == "..")
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

fn lock_pair(aff_path: &Path, lock: fn(&File) -> io::Result<()>) -> io::Result<File> {
    // Keep this file: unlinking it could let two processes lock different files for the same pair.
    let file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(aff_path.with_extension("lock"))?;
    lock(&file)?;
    Ok(file)
}

fn stage_write(dir: &Path, path: &Path, text: &str) -> Result<tempfile::NamedTempFile, String> {
    let error = |e| format!("Could not stage {}: {e}", file_name(path));
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(error)?;
    file.write_all(text.as_bytes()).map_err(error)?;
    Ok(file)
}

/// Turn dictionary files into checked UTF-8 text: decode them using the encoding the `.aff`
/// file names, and drop the occasional word list line the reader can't parse.
pub fn prepare(aff: &[u8], dic: &[u8]) -> Result<(String, String), String> {
    let encoding = encoding_of(aff);
    let aff = decode(aff, encoding);
    let dic = decode(dic, encoding);
    let mut aff_lines: Vec<String> = aff.lines().map(str::to_owned).collect();
    // Now it is UTF-8, whatever it was before.
    if let Some(set) = aff_lines.iter_mut().find(|l| l.starts_with("SET")) {
        *set = "SET UTF-8".to_owned();
    }
    let mut dic_lines: Vec<&str> = dic.lines().collect();
    // Like Hunspell, skip what can't be read rather than refusing the whole dictionary.
    for _ in 0..=MAX_BAD_LINES {
        let (aff, dic) = (aff_lines.join("\n") + "\n", dic_lines.join("\n"));
        let Err(e) = Dictionary::new(&aff, &dic) else {
            return Ok((aff, dic));
        };
        let fixed = match (e.source, e.line_number) {
            (ParseDictionaryErrorSource::Dic, Some(n)) if n >= 2 && n <= dic_lines.len() => {
                dic_lines.remove(n - 1);
                true
            }
            (ParseDictionaryErrorSource::Aff, Some(n)) => skip_aff_line(&mut aff_lines, n),
            _ => false,
        };
        if !fixed {
            return Err(format!("This dictionary can't be used: {e}"));
        }
        log::info!("Skipped part of a dictionary the reader can't parse ({e})");
    }
    Err("This dictionary can't be used: too many lines can't be read".to_owned())
}

/// Leave out the `.aff` rule on line `n` (1-based): one affix of a group (fixing the group's
/// count), a whole affix group if its header is broken, or all compound rules.
fn skip_aff_line(lines: &mut Vec<String>, n: usize) -> bool {
    let Some(line) = lines.get(n.wrapping_sub(1)).cloned() else { return false };
    let parts: Vec<&str> = line.split_whitespace().collect();
    match parts.as_slice() {
        [kind @ ("SFX" | "PFX"), flag, ..] => {
            let fields = |l: &String| l.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
            let is_group = |l: &String| {
                let p = fields(l);
                p.len() >= 2 && p[0] == *kind && p[1] == *flag
            };
            let header = lines.iter().position(|l| {
                let p = fields(l);
                is_group(l) && p.len() >= 4 && matches!(p[2].as_str(), "Y" | "N") && p[3].parse::<usize>().is_ok()
            });
            match header {
                Some(h) if h != n - 1 => {
                    lines.remove(n - 1);
                    let mut p = fields(&lines[h]);
                    let count = p[3].parse::<usize>().unwrap_or(1).saturating_sub(1);
                    p[3] = count.to_string();
                    lines[h] = p.join(" ");
                }
                _ => lines.retain(|l| !is_group(l)),
            }
            true
        }
        ["COMPOUNDRULE", ..] => {
            lines.retain(|l| !l.starts_with("COMPOUNDRULE"));
            true
        }
        _ => false,
    }
}

/// The encoding named on the `.aff` file's `SET` line (UTF-8 if there is none and the file is
/// valid UTF-8, otherwise Latin-1, Hunspell's default).
fn encoding_of(aff: &[u8]) -> &'static encoding_rs::Encoding {
    let text = String::from_utf8_lossy(aff);
    let set = text.lines().find_map(|l| l.trim_start_matches('\u{feff}').strip_prefix("SET")).map(str::trim);
    let label = set.map(|s| {
        let s = s.to_lowercase();
        // Hunspell writes "ISO8859-1"; the standard label is "iso-8859-1".
        if let Some(rest) = s.strip_prefix("iso8859") { format!("iso-8859{rest}") } else { s }
    });
    match label.as_deref().and_then(|l| encoding_rs::Encoding::for_label(l.as_bytes())) {
        Some(e) => e,
        None if std::str::from_utf8(aff).is_ok() => encoding_rs::UTF_8,
        None => encoding_rs::WINDOWS_1252,
    }
}

fn decode(bytes: &[u8], encoding: &'static encoding_rs::Encoding) -> String {
    // A byte-order mark wins over the SET line.
    let (text, _, _) = encoding.decode(bytes);
    text.trim_start_matches('\u{feff}').replace("\r\n", "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn temp_dir(name: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!("dotmdpad-dict-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    const AFF: &str = "SET UTF-8\nTRY esianrtolcdugmphbyfvkwz\n\nSFX S Y 1\nSFX S 0 s .\n";

    #[test]
    fn latin1_dictionaries_are_converted() {
        let aff = b"SET ISO8859-1\r\nTRY abc\r\n";
        let dic = b"2\r\nstra\xdfe\r\ngr\xfcn\r\n";
        let (aff, dic) = prepare(aff, dic).unwrap();
        assert!(aff.starts_with("SET UTF-8\n"));
        assert_eq!(dic, "2\nstraße\ngrün");
        let d = Dictionary::new(&aff, &dic).unwrap();
        assert!(d.check("straße") && d.check("grün"));

        // Greek (ISO 8859-7) and Polish (ISO 8859-2).
        let (_, dic) = prepare(b"SET ISO8859-7\n", b"1\n\xe1\xe2\xe3\n").unwrap();
        assert_eq!(dic, "1\nαβγ");
        let (_, dic) = prepare(b"SET ISO8859-2\n", b"1\n\xb1\xea\n").unwrap();
        assert_eq!(dic, "1\nąę");
        // No SET line, UTF-8 with a byte-order mark.
        let (aff, dic) = prepare("\u{feff}TRY a\n".as_bytes(), "\u{feff}1\nação\n".as_bytes()).unwrap();
        assert_eq!(aff, "TRY a\n");
        assert_eq!(dic, "1\nação");
    }

    #[test]
    fn unreadable_lines_are_dropped() {
        // Numeric flags (like the Danish dictionary): "A/S" has the flag "S\"", which is not a number.
        let aff = "SET UTF-8\nFLAG num\nSFX 1 Y 1\nSFX 1 0 s .\n";
        let dic = "4\ncat/1\n\"A/S\"\ndog/1\nfish\n";
        let (_, dic) = prepare(aff.as_bytes(), dic.as_bytes()).unwrap();
        assert_eq!(dic, "4\ncat/1\ndog/1\nfish");
        let d = Dictionary::new(aff, &dic).unwrap();
        assert!(d.check("cats") && d.check("dog") && !d.check("dogz"));
    }

    #[test]
    fn broken_affix_rules_are_skipped() {
        // One bad suffix in a group (numeric flags can't be "17X"): only it goes, and the
        // group's count is fixed.
        let aff = "FLAG num\nSFX 1 Y 3\nSFX 1 0 s .\nSFX 1 0 x/17X .\nSFX 1 0 es .\nSFX 2 Y 1\nSFX 2 0 ing .\n";
        let (aff, dic) = prepare(aff.as_bytes(), b"2\ncat/1\nwalk/2\n").unwrap();
        assert!(aff.contains("SFX 1 Y 2\nSFX 1 0 s .\nSFX 1 0 es .\n"), "{aff}");
        let d = Dictionary::new(&aff, &dic).unwrap();
        assert!(d.check("cats") && d.check("cates") && d.check("walking") && !d.check("catx"));

        // A broken group header: the whole group goes.
        let aff = "FLAG num\nSFX 0 N 1\nSFX 0 0 eminle .\nSFX 2 Y 1\nSFX 2 0 ing .\n";
        let (aff, _) = prepare(aff.as_bytes(), b"1\nwalk/2\n").unwrap();
        assert_eq!(aff, "FLAG num\nSFX 2 Y 1\nSFX 2 0 ing .\n");
    }

    #[test]
    fn install_list_read_and_remove() {
        let dir = temp_dir("store");
        let store = Store::new(dir.0.join("dictionaries"));
        assert!(store.installed().is_empty());
        store.install("de_DE_frami", AFF.as_bytes(), b"1\nhund/S\n").unwrap();
        store.install("xx_TEST", AFF.as_bytes(), b"1\nword\n").unwrap();
        assert_eq!(store.installed(), ["de_DE_frami", "xx_TEST"], "sorted by name: German before xx_TEST");
        let (_, dic) = store.read("de_DE_frami").unwrap();
        assert_eq!(dic, "1\nhund/S");
        store.remove("de_DE_frami").unwrap();
        assert_eq!(store.installed(), ["xx_TEST"]);
    }

    #[test]
    fn installing_a_dictionary_does_not_touch_the_old_shared_temp_name() {
        let dir = temp_dir("unique-temp");
        let store = Store::new(dir.0.clone());
        let old_temp = dir.0.join("test.tmp");
        std::fs::write(&old_temp, "untouched").unwrap();

        store.install("test", AFF.as_bytes(), b"1\nword\n").unwrap();
        assert_eq!(std::fs::read_to_string(old_temp).unwrap(), "untouched");
        assert_eq!(store.read("test").unwrap(), (AFF.to_owned(), "1\nword".to_owned()));
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 4);
    }

    #[test]
    fn installing_waits_for_the_same_dictionary_pair() {
        use std::sync::mpsc::{RecvTimeoutError, channel};
        use std::time::Duration;

        let dir = temp_dir("pair-lock");
        let store = Store::new(dir.0.clone());
        store.install("test", AFF.as_bytes(), b"1\nbefore\n").unwrap();
        let (aff, dic) = store.files("test").unwrap();
        std::thread::scope(|scope| {
            let lock = lock_pair(&aff, File::lock).unwrap();
            let (started_tx, started_rx) = channel();
            let (done_tx, done_rx) = channel();
            let other_store = Store::new(dir.0.clone());
            scope.spawn(move || {
                started_tx.send(()).unwrap();
                let _ = done_tx.send(other_store.install("test", b"SET UTF-8\nTRY abc\n", b"1\nafter\n"));
            });
            started_rx.recv().unwrap();
            assert!(matches!(done_rx.recv_timeout(Duration::from_millis(100)), Err(RecvTimeoutError::Timeout)));
            assert_eq!(std::fs::read_to_string(&aff).unwrap(), AFF);
            assert_eq!(std::fs::read_to_string(&dic).unwrap(), "1\nbefore");
            drop(lock);
            done_rx.recv().unwrap().unwrap();
        });
        assert_eq!(store.read("test").unwrap(), ("SET UTF-8\nTRY abc\n".to_owned(), "1\nafter".to_owned()));
    }

    #[test]
    fn install_from_files() {
        let dir = temp_dir("files");
        let store = Store::new(dir.0.join("dictionaries"));
        // Hunspell files side by side.
        std::fs::write(dir.0.join("fo_FO.aff"), AFF).unwrap();
        std::fs::write(dir.0.join("fo_FO.dic"), "1\norð\n").unwrap();
        assert_eq!(store.install_file(&dir.0.join("fo_FO.dic")).unwrap(), ["fo_FO"]);
        std::fs::write(dir.0.join("lone.aff"), AFF).unwrap();
        assert!(store.install_file(&dir.0.join("lone.aff")).unwrap_err().contains("lone.dic"));

        // A LibreOffice extension with two dictionaries.
        let oxt = dir.0.join("dict.oxt");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&oxt).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for (name, text) in [
            ("dictionaries.xcu", "<xml/>"),
            ("dictionaries/nl_NL.aff", AFF),
            ("dictionaries/nl_NL.dic", "1\nhuis\n"),
            ("dictionaries/nl_BE.aff", AFF),
            ("dictionaries/nl_BE.dic", "1\nhuis\n"),
            ("hyph_nl.dic", "hyphenation patterns, no .aff"),
        ] {
            zip.start_file(name, options).unwrap();
            std::io::Write::write_all(&mut zip, text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let mut codes = store.install_file(&oxt).unwrap();
        codes.sort();
        assert_eq!(codes, ["nl_BE", "nl_NL"]);
        assert!(store.install_file(&dir.0.join("fo_FO.aff").with_extension("txt")).is_err());
    }

    #[test]
    fn rejects_path_traversal_and_invalid_codes() {
        let dir = temp_dir("zipslip");
        let store = Store::new(dir.0.join("dictionaries"));

        for bad in ["../escape", "..\\escape", "a/b", "a\\b", "C:evil", "CON", "nul.txt", ".hidden", ""] {
            assert!(store.install(bad, AFF.as_bytes(), b"1\nword\n").is_err(), "install should reject {bad:?}");
            assert!(store.read(bad).is_none(), "read should reject {bad:?}");
            assert!(store.remove(bad).is_err(), "remove should reject {bad:?}");
        }
        assert!(!dir.0.join("escape.aff").exists());
        assert!(!dir.0.join("escape.dic").exists());

        // Malicious .oxt with backslash and forward-slash traversal and drive-prefixed entries.
        let oxt = dir.0.join("evil.oxt");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&oxt).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for (name, text) in [
            ("..\\..\\escaped.aff", AFF),
            ("..\\..\\escaped.dic", "1\nword\n"),
            ("../escaped2.aff", AFF),
            ("../escaped2.dic", "1\nword\n"),
            ("C:\\abs.aff", AFF),
            ("C:\\abs.dic", "1\nword\n"),
        ] {
            zip.start_file(name, options).unwrap();
            std::io::Write::write_all(&mut zip, text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        assert!(store.install_file(&oxt).is_err());
        assert!(store.installed().is_empty());
        assert!(!dir.0.join("escaped.aff").exists());
        assert!(!dir.0.join("escaped2.aff").exists());
    }

    /// Downloads a small dictionary from GitHub: `cargo test real_download -- --ignored`.
    #[test]
    #[ignore]
    fn real_download() {
        let dir = temp_dir("download");
        let store = Store::new(dir.0.join("dictionaries"));
        let entry = CATALOG.iter().find(|d| d.code == "vi_VN").unwrap();
        store.download(entry).unwrap();
        assert_eq!(store.installed(), ["vi_VN"]);
        let (aff, dic) = store.read("vi_VN").unwrap();
        assert!(Dictionary::new(&aff, &dic).unwrap().check("xin"));
        // A big one in Latin-1.
        let entry = CATALOG.iter().find(|d| d.code == "de_DE_frami").unwrap();
        store.download(entry).unwrap();
        let (aff, dic) = store.read("de_DE_frami").unwrap();
        let d = Dictionary::new(&aff, &dic).unwrap();
        assert!(d.check("Straße") && d.check("grün") && !d.check("Strasse"));
    }

    #[test]
    fn catalog_and_names() {
        assert_eq!(name_of("de_DE_frami"), "German (Germany)");
        assert_eq!(name_of("da_DK"), "Danish");
        assert_eq!(name_of("xx_YY"), "xx_YY");
        let codes: Vec<&str> = for_locale("de-AT").iter().map(|d| d.code).collect();
        assert_eq!(codes[0], "de_AT_frami");
        assert_eq!(codes.len(), 3);
        assert_eq!(for_locale("sv-SE")[0].code, "sv_SE");
        assert_eq!(for_locale("nb-NO")[0].code, "nb_NO");
        assert!(for_locale("xx").is_empty());
        let mut seen = std::collections::HashSet::new();
        assert!(CATALOG.iter().all(|d| seen.insert(d.code)), "codes are unique");
        assert_eq!(CATALOG.iter().find(|d| d.code == "fr").unwrap().page(), format!("{PAGE_BASE}fr_FR/dictionaries"));
    }

    /// Checks every dictionary in the catalog. Needs a copy of the LibreOffice repository's
    /// files: `DOTMDPAD_DICTIONARIES=path cargo test --release every_catalog -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn every_catalog_dictionary_can_be_used() {
        let root = PathBuf::from(std::env::var("DOTMDPAD_DICTIONARIES").expect("set DOTMDPAD_DICTIONARIES"));
        let mut failed = Vec::new();
        for entry in CATALOG {
            let t = std::time::Instant::now();
            let aff = std::fs::read(root.join(format!("{}.aff", entry.path))).unwrap();
            let dic = std::fs::read(root.join(format!("{}.dic", entry.path))).unwrap();
            match prepare(&aff, &dic) {
                Ok((aff, dic)) => {
                    let t2 = std::time::Instant::now();
                    let d = Dictionary::new(&aff, &dic).unwrap();
                    let first = dic.lines().nth(1).unwrap_or_default().split(['/', '\t', ' ']).next().unwrap_or_default();
                    println!(
                        "{:<12} ok   prepare {:>6.0?} load {:>6.0?}  first word {:?} known: {}",
                        entry.code,
                        t.elapsed(),
                        t2.elapsed(),
                        first,
                        d.check(first)
                    );
                }
                Err(e) => {
                    println!("{:<12} FAIL {e}", entry.code);
                    failed.push(entry.code);
                }
            }
        }
        assert!(failed.is_empty(), "failed: {failed:?}");
    }
}

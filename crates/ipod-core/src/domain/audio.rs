//! 音声の形式と曲の種類、転送するときの変換先 (値と規則だけ。ファイルは読まない)

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Mp3,
    Aac,
    Alac,
    Wav,
    Aiff,
    /// ALAC に変換して転送 (FLAC など)
    ConvertLossless,
    /// FLAC のまま (iPod OS で、設定の「FLAC をそのまま送る」のとき。`AddOptions::flac_as_is`)
    Flac,
    /// AAC に変換して転送 (Ogg / Opus / WMA など)
    ConvertLossy,
}

impl Format {
    pub fn needs_conversion(self) -> bool {
        matches!(self, Format::ConvertLossless | Format::ConvertLossy)
    }
}

/// 曲の種類。iPod OS では iTunesDB の mediatype と「続きから再生」などの印、
/// Rockbox では置くフォルダ (Podcasts / Audiobooks) で表す
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaKind {
    #[default]
    Music,
    Podcast,
    Audiobook,
}

/// 変換先の形式。設定には "alac" / "aac:256" / "mp3:320" / "mp3vbr:0" の文字列で持つ。
/// カスタムの変換先 (`Custom`) は文字列からは作らず、設定のプリセットから `CustomTarget::new` で作る
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConvertTarget {
    /// 劣化なし (16bit / 48kHz まで)
    Alac,
    Aac { kbps: u32 },
    Mp3 { kbps: u32 },
    /// MP3 の可変ビットレート (LAME の -V。0 が最高の音質)
    Mp3Vbr { quality: u8 },
    /// 設定で作った変換先 (形式と ffmpeg の符号化の引数)
    Custom(CustomTarget),
}

impl ConvertTarget {
    /// 可逆圧縮の曲の既定: ALAC
    pub const LOSSLESS_DEFAULT: ConvertTarget = ConvertTarget::Alac;
    /// 非可逆の曲の既定: AAC 256kbps
    pub const LOSSY_DEFAULT: ConvertTarget = ConvertTarget::Aac { kbps: 256 };

    /// 設定の文字列を読む。知らない値・範囲外のビットレートは None
    pub fn parse(s: &str) -> Option<Self> {
        let (codec, rate) = s.split_once(':').unwrap_or((s, ""));
        let kbps = |max: u32| rate.parse::<u32>().ok().filter(|k| (64..=max).contains(k));
        match codec {
            "alac" => Some(ConvertTarget::Alac),
            "aac" => kbps(320).map(|kbps| ConvertTarget::Aac { kbps }),
            "mp3" => kbps(320).map(|kbps| ConvertTarget::Mp3 { kbps }),
            "mp3vbr" => rate.parse::<u8>().ok().filter(|q| *q <= 9).map(|quality| ConvertTarget::Mp3Vbr { quality }),
            _ => None,
        }
    }

    /// 変換後のファイルの種類 (iTunesDB に書く形式)
    pub fn format(&self) -> Format {
        match self {
            ConvertTarget::Alac => Format::Alac,
            ConvertTarget::Aac { .. } => Format::Aac,
            ConvertTarget::Mp3 { .. } | ConvertTarget::Mp3Vbr { .. } => Format::Mp3,
            ConvertTarget::Custom(c) => c.format.format(),
        }
    }

    pub fn ext(&self) -> &'static str {
        match self.format() {
            Format::Mp3 => "mp3",
            _ => "m4a",
        }
    }

    /// 非可逆の曲をこの形式にするときの境目のビットレート。これより十分高い曲だけ変換する。None なら非可逆の曲は変換しない
    fn lossy_threshold(&self) -> Option<u32> {
        match self {
            ConvertTarget::Alac => None,
            ConvertTarget::Aac { kbps } | ConvertTarget::Mp3 { kbps } => Some(*kbps),
            // LAME の -V の平均のビットレートの目安を、近い固定ビットレートの段に丸めたもの
            ConvertTarget::Mp3Vbr { quality } => Some([256, 224, 192, 176, 160, 128, 112, 96, 80, 64][(*quality).min(9) as usize]),
            ConvertTarget::Custom(c) => (c.format != CustomFormat::Alac && c.kbps > 0).then_some(c.kbps),
        }
    }

    /// 「変換して転送」(形式を選んで送る) のとき、その曲をこの形式にするか。`bitrate_kbps` は元の曲のビットレート (0 = 分からない)。
    /// ロスレスの曲 (ALAC・WAV・AIFF・FLAC など) と、iPod で再生できない形式はいつも変換する。MP3・AAC は選んだビットレートより
    /// 高いときだけ (iTunes の「ビットレートの高い曲を変換」と同じ。低い曲を上げても音は良くならず、大きくなるだけ)。
    /// 可変ビットレートの曲は少し上下するので、1 割の幅を見る
    pub fn should_convert(&self, fmt: Format, bitrate_kbps: u32) -> bool {
        match fmt {
            Format::ConvertLossless | Format::ConvertLossy | Format::Flac => true,
            Format::Wav | Format::Aiff => true,
            Format::Alac => self.format() != Format::Alac,
            Format::Mp3 | Format::Aac => self.lossy_threshold().is_some_and(|kbps| bitrate_kbps > kbps + kbps / 10),
        }
    }
}

/// カスタムの変換先の形式 (入れ物と iTunesDB に書く種類)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CustomFormat {
    /// AAC (.m4a)
    Aac,
    /// ALAC (.m4a)
    Alac,
    /// MP3 (.mp3)
    Mp3,
}

impl CustomFormat {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "aac" => Some(CustomFormat::Aac),
            "alac" => Some(CustomFormat::Alac),
            "mp3" => Some(CustomFormat::Mp3),
            _ => None,
        }
    }

    fn format(self) -> Format {
        match self {
            CustomFormat::Aac => Format::Aac,
            CustomFormat::Alac => Format::Alac,
            CustomFormat::Mp3 => Format::Mp3,
        }
    }
}

/// カスタムの変換先。ffmpeg の引数のうち、符号化の設定 (コーデック・ビットレート・品質・サンプリング周波数など) だけを持つ。
/// 入力と出力のファイル・タグ・ジャケットはアプリが決める。ffmpeg の引数では別のファイルを読み書きできる
/// (`-i`・出力先・`-filter_script` など) ので、使ってよいオプションの一覧 (`OPTIONS`) にあるものだけを受け付ける。
/// 値はこの型を通してしか作れない (`new` で確かめる)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomTarget {
    format: CustomFormat,
    args: Vec<String>,
    kbps: u32,
}

/// カスタムの変換先で使ってよい ffmpeg のオプション (先頭の - を除いた名前)。どれも値を 1 つとる。
/// `:a` / `:a:0` の付いた形 (`-c:a` など) も同じ扱い
const CUSTOM_OPTIONS: &[&str] = &[
    // 共通
    "c", "codec", "acodec", "b", "ab", "q", "qscale", "aq", "ar", "ac", "sample_fmt", "profile", "compression_level", "cutoff",
    "global_quality", "frame_size",
    // ffmpeg の AAC
    "aac_coder", "aac_ms", "aac_is", "aac_pns", "aac_tns", "aac_ltp", "aac_pred",
    // Apple の AAC (macOS の aac_at)
    "aac_at_mode", "aac_at_quality",
    // LAME (libmp3lame)
    "joint_stereo", "reservoir", "abr", "copyright", "original",
    // fdk-aac (自分で作った ffmpeg)
    "vbr", "afterburner", "eld_sbr", "signaling",
];

impl CustomTarget {
    /// 設定の値から作る。`args` は空白で区切った ffmpeg のオプション。使えないオプション・値があればその理由を返す
    pub fn new(format: CustomFormat, args: &str, kbps: u32) -> std::result::Result<Self, String> {
        let words: Vec<&str> = args.split_whitespace().collect();
        let mut out = Vec::new();
        let mut i = 0;
        while i < words.len() {
            let opt = words[i];
            let name = opt.strip_prefix('-').filter(|n| !n.is_empty()).ok_or_else(|| crate::t!("「{w}」はオプションではありません (- で始まる名前と値の組で書きます)", w = opt))?;
            let base = name.strip_suffix(":a:0").or_else(|| name.strip_suffix(":a")).unwrap_or(name);
            if !CUSTOM_OPTIONS.contains(&base) {
                return Err(crate::t!("{o} は使えません (符号化の設定だけを指定できます)", o = opt));
            }
            let value = *words.get(i + 1).ok_or_else(|| crate::t!("{o} の値がありません", o = opt))?;
            let numeric = value.parse::<f64>().is_ok();
            let plain = value.chars().all(|c| c.is_ascii_alphanumeric() || "._+-:".contains(c));
            if (value.starts_with('-') && !numeric) || !plain {
                return Err(crate::t!("{o} の値「{v}」は使えません", o = opt, v = value));
            }
            out.push(opt.to_string());
            out.push(value.to_string());
            i += 2;
        }
        Ok(CustomTarget { format, args: out, kbps: kbps.min(10_000) })
    }

    pub fn format(&self) -> CustomFormat {
        self.format
    }

    /// 確かめ済みの引数 (オプションと値が交互に並ぶ)
    pub fn args(&self) -> &[String] {
        &self.args
    }

    /// 指定した引数に、このオプション (`:a` などの付いた形も) があるか
    pub fn has_option(&self, names: &[&str]) -> bool {
        self.args.iter().step_by(2).any(|o| {
            let n = o.trim_start_matches('-');
            let base = n.strip_suffix(":a:0").or_else(|| n.strip_suffix(":a")).unwrap_or(n);
            names.contains(&base)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_lossless_and_higher_bitrates_only() {
        let aac = ConvertTarget::Aac { kbps: 192 };
        for f in [Format::Alac, Format::Wav, Format::Aiff, Format::ConvertLossless, Format::ConvertLossy] {
            assert!(aac.should_convert(f, 0), "{f:?}");
        }
        assert!(aac.should_convert(Format::Mp3, 320));
        assert!(aac.should_convert(Format::Aac, 256));
        // 同じくらい・低いビットレート、分からないものは送るだけ
        assert!(!aac.should_convert(Format::Mp3, 200));
        assert!(!aac.should_convert(Format::Aac, 128));
        assert!(!aac.should_convert(Format::Mp3, 0));
        // ALAC にするときは、非可逆の曲と ALAC の曲はそのまま
        assert!(!ConvertTarget::Alac.should_convert(Format::Mp3, 320));
        assert!(!ConvertTarget::Alac.should_convert(Format::Alac, 900));
        assert!(ConvertTarget::Alac.should_convert(Format::Wav, 1411));
        // MP3 V0 は 256kbps より高い曲だけ。カスタムは目安のビットレートで決め、目安が無ければ非可逆の曲は変換しない
        let v0 = ConvertTarget::Mp3Vbr { quality: 0 };
        assert!(v0.should_convert(Format::Aac, 320) && !v0.should_convert(Format::Mp3, 256));
        let custom = |f, kbps| ConvertTarget::Custom(CustomTarget::new(f, "-c:a libmp3lame -q:a 0", kbps).unwrap());
        assert!(custom(CustomFormat::Mp3, 192).should_convert(Format::Mp3, 320));
        assert!(!custom(CustomFormat::Mp3, 0).should_convert(Format::Mp3, 320));
        assert!(custom(CustomFormat::Mp3, 0).should_convert(Format::ConvertLossless, 0));
        assert!(!custom(CustomFormat::Alac, 999).should_convert(Format::Alac, 900));
    }

    #[test]
    fn parses_mp3_vbr() {
        assert_eq!(ConvertTarget::parse("mp3vbr:0"), Some(ConvertTarget::Mp3Vbr { quality: 0 }));
        assert_eq!(ConvertTarget::parse("mp3vbr:2").map(|t| t.ext()), Some("mp3"));
        assert_eq!(ConvertTarget::parse("mp3vbr:10"), None);
    }

    /// 符号化の設定だけを受け付け、ファイルを読み書きできるオプションや出力先は弾く
    #[test]
    fn custom_target_accepts_only_encoder_options() {
        let ok = |a: &str| CustomTarget::new(CustomFormat::Aac, a, 0).map(|t| t.args().join(" "));
        assert_eq!(ok("-c:a libmp3lame  -q:a 0").unwrap(), "-c:a libmp3lame -q:a 0");
        assert!(ok("-c:a aac_at -aac_at_mode cvbr -b:a 256k").is_ok());
        assert!(ok("-acodec aac -cutoff 20000 -ar 44100 -compression_level -1").is_ok());
        assert!(ok("").unwrap().is_empty());
        for bad in [
            "-i other.flac",
            "-c:a aac out.m4a",
            "-y",
            "-f mp3",
            "-filter_script x.txt",
            "-af amovie=x.flac",
            "-c:v libx264",
            "-b:a",
            "-c:a -i",
            "-b:a 256k;rm",
            "-metadata title=x",
            "-c:a aac /tmp/out.m4a",
        ] {
            assert!(ok(bad).is_err(), "{bad}");
        }
        let t = CustomTarget::new(CustomFormat::Mp3, "-codec:a:0 libmp3lame -ar 44100", 0).unwrap();
        assert!(t.has_option(&["c", "codec", "acodec"]) && t.has_option(&["ar"]) && !t.has_option(&["b"]));
    }
}

//! What stopped a recording. Windows and FFmpeg only give numbers and half sentences; here
//! they become a kind of trouble that Rewind knows how to get over, and words for people.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Trouble {
    /// Windows took the screen away from every recorder for a moment: a protected video came or
    /// went, a game switched to full screen, the PC was locked, a program asked for more rights.
    CutOff,
    /// Nobody may record the lock screen, or Windows' question for administrator rights.
    Locked,
    /// Windows lets only a few programs record a screen at the same time.
    TooMany,
    /// The graphics driver crashed or was updated.
    Driver,
    /// The graphics card didn't take another recording.
    Encoder,
    DiskFull,
    /// No error, but nothing came any more.
    Stuck,
    /// The PC couldn't keep up, or slept.
    Behind,
    /// The monitor is gone.
    Unplugged,
    Other,
}

use Trouble::*;

/// What gives each kind away. The first one that fits counts: an error often drags others along.
const SIGNS: &[(Trouble, &[&str])] = &[
    (DiskFull, &["no space left", "not enough space on the disk"]),
    (Driver, &["887a0005", "887a0006", "887a0007", "887a0020"]),
    (CutOff, &["887a0026", "output parameters changed"]),
    (TooMany, &["too many open duplication", "887a0022"]),
    (Locked, &["duplication access denied", "80070005", "887a002b", "887a0028"]),
    (Unplugged, &["monitor was unplugged"]),
    (Stuck, &["no picture for", "no picture from", "acquirenextframe timeout"]),
    (Behind, &["can't keep up", "was asleep"]),
    (Encoder, &["openencodesessionex", "no capable devices", "nvencodeapi", "nvenc api", "driver for nvenc", "initializeencoder", "encodepicture", "amfrt64", "createcomponent(", "encoder->init", "mfx session", "opening encoder"]),
];

impl Trouble {
    pub fn of(said: &str) -> Self {
        let s = said.to_lowercase();
        SIGNS.iter().find(|(_, signs)| signs.iter().any(|x| s.contains(x))).map(|(t, _)| *t).unwrap_or(Other)
    }

    /// Does the cheap way of recording (FFmpeg's own grabber) stumble over this, but not
    /// Rewind's grabber?
    pub fn only_direct(self) -> bool {
        matches!(self, CutOff | Locked | Stuck)
    }

    /// For people. Nothing for `Other`: then what was said is all there is.
    pub fn words(self) -> &'static str {
        match self {
            CutOff => "Windows interrupted the recording for a moment. It does that when a protected video starts or stops, a game switches to full screen or the PC is locked.",
            Locked => "Windows doesn't let anybody record the lock screen or its question for administrator rights. Recording goes on by itself afterwards.",
            TooMany => "Too many programs are recording this screen. Close one of them, for example OBS, Medal, NVIDIA's or AMD's recorder, or a shared screen.",
            Driver => "The graphics driver restarted. Rewind starts recording again by itself.",
            Encoder => "The graphics card didn't accept another recording. Close other recorders, or update the graphics driver.",
            DiskFull => "The disk is full, so Rewind can't record. Free some space.",
            Stuck => "No new pictures came from the screen, so Rewind starts recording again.",
            Behind => "The PC was asleep or too busy to record. Rewind starts recording again by itself.",
            Unplugged => "The recorded monitor isn't connected.",
            Other => "",
        }
    }
}

/// Words for people, or what was said if there are none.
pub fn plain(said: &str) -> String {
    match Trouble::of(said).words() {
        "" => said.lines().last().unwrap_or("").trim().to_string(),
        w => w.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_get_a_kind() {
        for (said, kind) in [
            // As FFmpeg and Windows really say them.
            ("[Parsed_ddagrab_0 @ 000001d5] AcquireNextFrame failed: 887a0026\nError while filtering: Generic error in an external library", CutOff),
            ("[Parsed_ddagrab_0 @ 0] Output parameters changed!", CutOff),
            ("Windows refused to share the screen: Access is denied. (0x80070005)", Locked),
            ("[Parsed_ddagrab_0 @ 0] Desktop duplication access denied", Locked),
            ("[Parsed_ddagrab_0 @ 0] Too many open duplication sessions", TooMany),
            ("[Parsed_ddagrab_0 @ 0] Initial DDA AcquireNextFrame timeout!", Stuck),
            ("[Parsed_ddagrab_0 @ 0] AcquireNextFrame failed: 887a0005\n[h264_nvenc @ 0] EncodePicture failed!: generic error (20)", Driver),
            ("[h264_nvenc @ 0] OpenEncodeSessionEx failed: out of memory (10): (no details)", Encoder),
            ("[h264_nvenc @ 0] No capable devices found", Encoder),
            ("[h264_nvenc @ 0] The minimum required Nvidia driver for nvenc is 570.0 or newer", Encoder),
            ("[h264_amf @ 0] CreateComponent(AMFVideoEncoderVCE_AVC) failed with error 30", Encoder),
            ("[h264_qsv @ 0] Error creating a MFX session: -9.", Encoder),
            ("[segment @ 0] Failure occurred when ending segment 'seg000012.ts'\nav_interleaved_write_frame(): No space left on device", DiskFull),
            ("the monitor was unplugged", Unplugged),
            ("the encoder can't keep up", Behind),
            ("something nobody has seen before", Other),
            ("", Other),
        ] {
            assert_eq!(Trouble::of(said), kind, "{said}");
        }
    }

    #[test]
    fn words_for_people() {
        for t in [CutOff, Locked, TooMany, Driver, Encoder, DiskFull, Stuck, Behind, Unplugged] {
            assert!(t.words().ends_with('.') && !t.words().contains("0x"), "{t:?}");
        }
        assert_eq!(plain("first line\nthe last one says it "), "the last one says it");
        assert!(plain("AcquireNextFrame failed: 887a0026").starts_with("Windows interrupted"));
    }
}

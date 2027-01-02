#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::string::String;
use core::fmt;

pub mod geometry {

    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct Point {
        pub x: f64,
        pub y: f64,
    }

    impl Point {
        pub const fn new(x: f64, y: f64) -> Self {
            Self { x, y }
        }
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct Size {
        pub width: f64,
        pub height: f64,
    }

    impl Size {
        pub const fn new(width: f64, height: f64) -> Self {
            Self { width, height }
        }

        pub fn is_positive(self) -> bool {
            self.width > 0.0 && self.height > 0.0
        }
    }

    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct Rect {
        pub x: f64,
        pub y: f64,
        pub width: f64,
        pub height: f64,
    }

    impl Rect {
        pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
            Self {
                x,
                y,
                width,
                height,
            }
        }

        pub fn right(self) -> f64 {
            self.x + self.width
        }

        pub fn bottom(self) -> f64 {
            self.y + self.height
        }

        pub fn center(self) -> Point {
            Point::new(self.x + self.width * 0.5, self.y + self.height * 0.5)
        }

        pub fn contains(self, point: Point) -> bool {
            point.x >= self.x
                && point.x <= self.right()
                && point.y >= self.y
                && point.y <= self.bottom()
        }

        pub fn intersection(self, other: Rect) -> Option<Rect> {
            let x = self.x.max(other.x);
            let y = self.y.max(other.y);
            let right = self.right().min(other.right());
            let bottom = self.bottom().min(other.bottom());
            (right > x && bottom > y).then_some(Rect::new(x, y, right - x, bottom - y))
        }

        pub fn clamp_to(self, bounds: Rect) -> Rect {
            // Non-finite inputs collapse to a finite origin/size so callers
            // never observe NaN coordinates after clamping.
            let finite_or = |value: f64, fallback: f64| {
                if value.is_finite() {
                    value
                } else {
                    fallback
                }
            };
            let bounds_x = finite_or(bounds.x, 0.0);
            let bounds_y = finite_or(bounds.y, 0.0);
            let bounds_w = finite_or(bounds.width, 0.0);
            let bounds_h = finite_or(bounds.height, 0.0);
            let width = finite_or(self.width, 0.0).min(bounds_w.max(0.0));
            let height = finite_or(self.height, 0.0).min(bounds_h.max(0.0));
            let max_x = bounds_x + bounds_w - width;
            let max_y = bounds_y + bounds_h - height;
            Rect::new(
                finite_or(self.x, bounds_x).clamp(bounds_x, max_x.max(bounds_x)),
                finite_or(self.y, bounds_y).clamp(bounds_y, max_y.max(bounds_y)),
                width,
                height,
            )
        }

        pub fn fit_within(self, bounds: Rect) -> Rect {
            if self.width <= 0.0
                || self.height <= 0.0
                || bounds.width <= 0.0
                || bounds.height <= 0.0
            {
                return Rect::default();
            }
            let scale = (bounds.width / self.width).min(bounds.height / self.height);
            let size = Size::new(self.width * scale, self.height * scale);
            Rect::new(
                bounds.x + (bounds.width - size.width) * 0.5,
                bounds.y + (bounds.height - size.height) * 0.5,
                size.width,
                size.height,
            )
        }

        pub fn snap(self, canvas: Rect, threshold: f64) -> Rect {
            let mut snapped = self;
            let threshold = threshold.abs();
            for target in [canvas.x, canvas.x + canvas.width * 0.5, canvas.right()] {
                if (self.x - target).abs() <= threshold {
                    snapped.x = target;
                }
                if (self.right() - target).abs() <= threshold {
                    snapped.x = target - self.width;
                }
            }
            for target in [canvas.y, canvas.y + canvas.height * 0.5, canvas.bottom()] {
                if (self.y - target).abs() <= threshold {
                    snapped.y = target;
                }
                if (self.bottom() - target).abs() <= threshold {
                    snapped.y = target - self.height;
                }
            }
            snapped
        }
    }
}

pub mod model {
    use super::*;
    use crate::geometry::Rect;

    pub type SceneId = u64;
    pub type SourceId = u64;

    #[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
    pub enum SourceKind {
        Display,
        Window,
        Camera,
        AudioInput,
        AudioOutput,
        Image,
        Media,
        Color,
        Text,
        Browser,
    }

    impl SourceKind {
        pub fn as_str(self) -> &'static str {
            match self {
                Self::Display => "display",
                Self::Window => "window",
                Self::Camera => "camera",
                Self::AudioInput => "mic",
                Self::AudioOutput => "desktop_audio",
                Self::Image => "image",
                Self::Media => "media",
                Self::Color => "color",
                Self::Text => "text",
                Self::Browser => "browser",
            }
        }

        pub fn parse(value: &str) -> Option<Self> {
            Some(match value {
                "display" => Self::Display,
                "window" => Self::Window,
                "camera" => Self::Camera,
                "mic" => Self::AudioInput,
                "desktop_audio" => Self::AudioOutput,
                "image" => Self::Image,
                "media" => Self::Media,
                "color" => Self::Color,
                "text" => Self::Text,
                "browser" => Self::Browser,
                _ => return None,
            })
        }

        pub fn is_audio(self) -> bool {
            matches!(
                self,
                Self::AudioInput | Self::AudioOutput | Self::Media | Self::Browser
            )
        }
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
    pub enum EncoderKind {
        X264,
        Vaapi,
        Nvenc,
    }

    impl EncoderKind {
        pub fn as_str(self) -> &'static str {
            match self {
                Self::X264 => "x264",
                Self::Vaapi => "vaapi",
                Self::Nvenc => "nvenc",
            }
        }

        pub fn label(self) -> &'static str {
            match self {
                Self::X264 => "x264 (CPU)",
                Self::Vaapi => "VA-API (GPU)",
                Self::Nvenc => "NVENC (GPU)",
            }
        }

        pub fn is_hardware(self) -> bool {
            !matches!(self, Self::X264)
        }
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
    pub enum StreamService {
        Twitch,
        YouTube,
        Kick,
        Custom,
    }

    impl StreamService {
        pub fn as_str(self) -> &'static str {
            match self {
                Self::Twitch => "twitch",
                Self::YouTube => "youtube",
                Self::Kick => "kick",
                Self::Custom => "custom",
            }
        }

        pub fn default_server(self) -> &'static str {
            match self {
                Self::Twitch => "rtmp://live.twitch.tv/app",
                Self::YouTube => "rtmp://a.rtmp.youtube.com/live2",
                Self::Kick => "rtmps://fa723fc1b171.global-contribute.live-video.net/app",
                Self::Custom => "rtmp://localhost/live",
            }
        }
    }

    #[derive(Clone, Debug, PartialEq)]
    pub struct Source {
        pub id: SourceId,
        pub name: String,
        pub kind: SourceKind,
        pub visible: bool,
        pub locked: bool,
        pub muted: bool,
        pub volume: f64,
        pub rect: Rect,
        pub detail: String,
    }

    impl Source {
        pub fn new(id: SourceId, name: impl Into<String>, kind: SourceKind) -> Self {
            Self {
                id,
                name: name.into(),
                kind,
                visible: true,
                locked: false,
                muted: false,
                volume: 1.0,
                rect: Rect::default(),
                detail: String::new(),
            }
        }
    }

    #[derive(Clone, Debug, PartialEq)]
    pub struct Scene {
        pub id: SceneId,
        pub name: String,
        pub sources: alloc::vec::Vec<Source>,
    }

    impl Scene {
        pub fn new(id: SceneId, name: impl Into<String>) -> Self {
            Self {
                id,
                name: name.into(),
                sources: alloc::vec::Vec::new(),
            }
        }

        pub fn add_source(&mut self, source: Source) {
            self.sources.push(source);
        }

        pub fn source(&self, id: SourceId) -> Option<&Source> {
            self.sources.iter().find(|source| source.id == id)
        }

        pub fn source_mut(&mut self, id: SourceId) -> Option<&mut Source> {
            self.sources.iter_mut().find(|source| source.id == id)
        }
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum StreamServiceKind {
        Rtmp,
        Rtmps,
    }

    #[derive(Clone, Debug, Eq, PartialEq)]
    pub struct StreamTarget {
        pub service: StreamService,
        pub server_url: String,
        pub credential_id: String,
    }

    fn stream_url_has_host(url: &str, prefix: &str) -> bool {
        let Some(rest) = url.strip_prefix(prefix) else {
            return false;
        };
        let authority = rest.split('/').next().unwrap_or("");
        let host = authority.split(':').next().unwrap_or("");
        !host.is_empty()
    }

    impl StreamTarget {
        pub fn validate(&self) -> Result<StreamServiceKind, CoreError> {
            if self.credential_id.is_empty() {
                return Err(CoreError::MissingCredential);
            }
            if stream_url_has_host(&self.server_url, "rtmp://") {
                Ok(StreamServiceKind::Rtmp)
            } else if stream_url_has_host(&self.server_url, "rtmps://") {
                Ok(StreamServiceKind::Rtmps)
            } else {
                Err(CoreError::InvalidUrl)
            }
        }
    }

    #[derive(Clone, Debug, Eq, PartialEq)]
    pub enum CoreError {
        InvalidUrl,
        MissingCredential,
        InvalidGeometry,
    }

    impl fmt::Display for CoreError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Self::InvalidUrl => write!(f, "the server URL must use rtmp:// or rtmps://"),
                Self::MissingCredential => write!(f, "a credential reference is required"),
                Self::InvalidGeometry => write!(f, "invalid geometry"),
            }
        }
    }
}

pub use geometry::{Point, Rect, Size};
pub use model::{
    CoreError, EncoderKind, Scene, SceneId, Source, SourceId, SourceKind, StreamService,
    StreamServiceKind, StreamTarget,
};

#[cfg(test)]
extern crate std;

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;
    use alloc::string::ToString;

    #[test]
    fn rect_intersection_and_clamp() {
        let a = Rect::new(10.0, 10.0, 100.0, 50.0);
        let b = Rect::new(50.0, 30.0, 100.0, 100.0);
        assert_eq!(a.intersection(b), Some(Rect::new(50.0, 30.0, 60.0, 30.0)));
        assert_eq!(
            a.clamp_to(Rect::new(0.0, 0.0, 80.0, 80.0)),
            Rect::new(0.0, 10.0, 80.0, 50.0)
        );
    }

    #[test]
    fn fit_and_snap_preserve_canvas() {
        let canvas = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let fitted = Rect::new(0.0, 0.0, 640.0, 480.0).fit_within(canvas);
        assert!((fitted.width - 1440.0).abs() < 0.001);
        assert!((fitted.height - 1080.0).abs() < 0.001);

        let snapped = Rect::new(3.0, 4.0, 200.0, 100.0).snap(canvas, 5.0);
        assert_eq!(snapped.x, 0.0);
        assert_eq!(snapped.y, 0.0);
    }

    #[test]
    fn scene_source_crud() {
        let mut scene = Scene::new(1, "Live");
        scene.add_source(Source::new(7, "Camera", SourceKind::Camera));
        assert!(scene.source(7).is_some());
        scene.source_mut(7).unwrap().visible = false;
        assert!(!scene.source(7).unwrap().visible);
    }

    #[test]
    fn stream_target_validation_does_not_contain_key_material() {
        let target = StreamTarget {
            service: StreamService::Twitch,
            server_url: StreamService::Twitch.default_server().to_string(),
            credential_id: "twitch-main".to_string(),
        };
        assert_eq!(target.validate(), Ok(StreamServiceKind::Rtmp));
        assert!(!format!("{target:?}").contains("live_secret"));
    }

    #[test]
    fn source_kind_codec_and_url_scheme_are_frozen() {
        for (kind, name) in [
            (SourceKind::Display, "display"),
            (SourceKind::Window, "window"),
            (SourceKind::Camera, "camera"),
            (SourceKind::AudioInput, "mic"),
            (SourceKind::AudioOutput, "desktop_audio"),
            (SourceKind::Image, "image"),
            (SourceKind::Media, "media"),
            (SourceKind::Color, "color"),
            (SourceKind::Text, "text"),
            (SourceKind::Browser, "browser"),
        ] {
            assert_eq!(kind.as_str(), name);
            assert_eq!(SourceKind::parse(name), Some(kind));
        }
        assert_eq!(SourceKind::parse("unknown"), None);
        assert!(SourceKind::AudioInput.is_audio());
        assert!(SourceKind::Media.is_audio());
        assert!(!SourceKind::Camera.is_audio());
        assert!(!EncoderKind::X264.is_hardware());
        assert!(EncoderKind::Vaapi.is_hardware());
        assert!(EncoderKind::Nvenc.is_hardware());

        let rtmps = StreamTarget {
            service: StreamService::Kick,
            server_url: StreamService::Kick.default_server().to_string(),
            credential_id: "kick-main".to_string(),
        };
        assert_eq!(rtmps.validate(), Ok(StreamServiceKind::Rtmps));
        let missing = StreamTarget {
            service: StreamService::Custom,
            server_url: "rtmp://localhost/live".to_string(),
            credential_id: String::new(),
        };
        assert_eq!(missing.validate(), Err(CoreError::MissingCredential));
        let bad = StreamTarget {
            service: StreamService::Custom,
            server_url: "https://example.invalid/live".to_string(),
            credential_id: "custom".to_string(),
        };
        assert_eq!(bad.validate(), Err(CoreError::InvalidUrl));
    }

    #[test]
    fn stream_target_rejects_rtmp_url_without_host() {
        let target = StreamTarget {
            service: StreamService::Custom,
            server_url: "rtmp://".into(),
            credential_id: "local".into(),
        };
        assert!(
            target.validate().is_err(),
            "rtmp:// with an empty host must be rejected"
        );
    }

    #[test]
    fn rect_contains_fit_and_snap_edges_are_frozen() {
        let canvas = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        assert!(canvas.contains(Point::new(0.0, 0.0)));
        assert!(canvas.contains(Point::new(1920.0, 1080.0)));
        assert!(!canvas.contains(Point::new(-0.1, 0.0)));
        assert_eq!(
            Rect::new(0.0, 0.0, 0.0, 10.0).fit_within(canvas),
            Rect::default()
        );
        let right = Rect::new(1718.0, 4.0, 200.0, 100.0).snap(canvas, 5.0);
        assert_eq!(right.x, 1720.0);
        assert_eq!(right.y, 0.0);
        let disjoint =
            Rect::new(0.0, 0.0, 10.0, 10.0).intersection(Rect::new(20.0, 20.0, 5.0, 5.0));
        assert_eq!(disjoint, None);
    }

    #[test]
    fn rect_clamp_to_keeps_nan_inputs_from_producing_nan() {
        let clamped =
            Rect::new(f64::NAN, 0.0, 10.0, 10.0).clamp_to(Rect::new(0.0, 0.0, 100.0, 100.0));
        assert!(
            clamped.x.is_finite() && clamped.y.is_finite(),
            "clamp_to must not leak NaN coordinates, got {clamped:?}"
        );
    }

    #[test]
    fn rect_snap_timing_smoke() {
        let canvas = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let start = std::time::Instant::now();
        let mut hits = 0u32;
        for _ in 0..200_000 {
            let rect = std::hint::black_box(Rect::new(3.0, 4.0, 200.0, 100.0));
            let snapped = rect.snap(std::hint::black_box(canvas), std::hint::black_box(5.0));
            if snapped.x == 0.0 && snapped.y == 0.0 {
                hits += 1;
            }
        }
        let elapsed = start.elapsed();
        assert_eq!(hits, 200_000);
        std::eprintln!(
            "rust Rect::snap 200000 calls in {:?} ({:.1} ns/op)",
            elapsed,
            elapsed.as_nanos() as f64 / 200_000.0
        );
    }
}

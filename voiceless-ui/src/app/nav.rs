use crate::{assets::Assets, ui::Language};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tab {
    Overview,
    Live,
    History,
    Settings,
    Setup,
    Engine,
    Vocabulary,
    Modes,
    Hotkeys,
    Jobs,
    Meetings,
    Review,
    Annotation,
    Diagnostics,
}

impl Tab {
    pub(super) const ALL: [Self; 14] = [
        Self::Overview,
        Self::Live,
        Self::History,
        Self::Settings,
        Self::Setup,
        Self::Engine,
        Self::Vocabulary,
        Self::Modes,
        Self::Hotkeys,
        Self::Jobs,
        Self::Meetings,
        Self::Review,
        Self::Annotation,
        Self::Diagnostics,
    ];

    pub(super) fn label(self, language: Language) -> &'static str {
        let (zh, en) = match self {
            Self::Overview => ("总览", "Overview"),
            Self::Live => ("实时", "Live"),
            Self::History => ("历史", "History"),
            Self::Settings => ("设置", "Settings"),
            Self::Setup => ("首次试说", "First phrase"),
            Self::Engine => ("识别引擎", "Recognition engine"),
            Self::Vocabulary => ("词库", "Vocabulary"),
            Self::Modes => ("模式与提示词", "Modes and prompts"),
            Self::Hotkeys => ("快捷键与上屏", "Shortcuts and typing"),
            Self::Jobs => ("文件转写", "File transcription"),
            Self::Meetings => ("会议录制", "Meeting capture"),
            Self::Review => ("会议校对", "Meeting review"),
            Self::Annotation => ("屏幕标注", "Screen annotation"),
            Self::Diagnostics => ("诊断", "Diagnostics"),
        };
        language.text(zh, en)
    }

    pub(super) fn short_label(self, language: Language) -> &'static str {
        match self {
            Self::Setup => language.text("试说", "Setup"),
            Self::Engine => language.text("引擎", "Engine"),
            Self::Vocabulary => language.text("词库", "Words"),
            Self::Modes => language.text("模式", "Modes"),
            Self::Hotkeys => language.text("快捷键", "Keys"),
            Self::Jobs => language.text("转写", "Files"),
            Self::Meetings => language.text("会议", "Meet"),
            Self::Review => language.text("校对", "Review"),
            Self::Annotation => language.text("标注", "Mark"),
            Self::Diagnostics => language.text("诊断", "Health"),
            _ => self.label(language),
        }
    }

    pub(super) fn id_slug(self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::Live => "live",
            Self::History => "history",
            Self::Settings => "settings",
            Self::Setup => "setup",
            Self::Engine => "engine",
            Self::Vocabulary => "vocabulary",
            Self::Modes => "modes",
            Self::Hotkeys => "hotkeys",
            Self::Jobs => "jobs",
            Self::Meetings => "meetings",
            Self::Review => "review",
            Self::Annotation => "annotation",
            Self::Diagnostics => "diagnostics",
        }
    }

    pub(super) fn icon(self) -> &'static str {
        match self {
            Self::Overview => Assets::OVERVIEW,
            Self::Live | Self::Setup | Self::Meetings => Assets::MIC,
            Self::Engine => Assets::CPU,
            Self::History => Assets::HISTORY,
            Self::Hotkeys => Assets::KEYBOARD,
            Self::Jobs => Assets::CLOCK,
            Self::Review => Assets::CHECK,
            Self::Modes => Assets::ZAP,
            Self::Vocabulary => Assets::COPY,
            Self::Annotation => Assets::OVERVIEW,
            Self::Diagnostics => Assets::BAR_CHART,
            Self::Settings => Assets::SLIDERS,
        }
    }
}

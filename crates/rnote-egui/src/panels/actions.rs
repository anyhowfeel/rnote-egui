//! Commands the panels emit for the application to execute, mirroring the GTK `app.*`/`win.*` actions.

use super::model::PenStyle;
use std::path::PathBuf;

/// Identifies a tab across reordering, e.g. for background work finishing later.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DocumentId(pub(crate) u64);

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    NewWindow,
    NewTab,
    CloseTab(usize),
    CloseActiveTab,
    ToggleTabsOverview,
    ActivateNextTab,
    ActivatePrevTab,
    /// Tab index, counted from the left.
    ActivateTab(usize),
    Quit,
    OpenDoc,
    SaveDoc,
    SaveDocAs,
    PrintDoc,
    ImportFile,
    ExportDoc,
    ExportDocPages,
    ExportSelection,
    ClipboardCopy,
    ClipboardCut,
    ClipboardPaste,
    OpenSettings,
    KeyboardShortcuts,
    Donate,
    About,
    ToggleFullscreen,
    ToggleFocusMode,
    OpenAppMenu,
    OpenCanvasMenu,
    DebugExportEngineState,
    DebugExportEngineConfig,

    ReturnOriginPage,
    ToggleSnapPositions,
    ClearDoc,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ZoomFitWidth,
    ZoomRealSize,
    AddPage,
    RemovePage,
    ResizeToFitContent,

    Undo,
    Redo,
    SelectPenStyle(PenStyle),
    /// Index into the color picker palette.
    SelectColorSetter(usize),
    SelectionSelectAll,
    SelectionDeselectAll,
    SelectionInvertColor,
    SelectionDuplicate,
    SelectionTrash,
    SelectionRecognizeFormula,
    SelectionRecognizeText,
    SelectionEditFormula,
    TeachHandwriting,
    ExportHandwriting,
    ImportHandwriting,
    ClearHandwriting,
    TextResetAttributes,
    TextApplyFont,
    TextToggleBold,
    TextToggleItalic,
    TextToggleUnderline,
    TextToggleStrikethrough,
    EmojiInsert(String),

    OpenFile(PathBuf),
    ReloadDoc(DocumentId),
    ShowInFileManager(PathBuf),
    FormatSavePreset,
    FormatRestorePreset,
    DocSavePreset,
    DocRestorePreset,
    InvertBackgroundColors,
}

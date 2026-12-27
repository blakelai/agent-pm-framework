use super::{
    completion::{self, History, Popup},
    editor::{Cell, Editor},
    markdown::{self, Rendered},
    progress::Progress,
    selection::{BlockSelection, Selection},
    tool_display,
    transcript::{self, Kind, Transcript},
};
use crate::retrieval::{Query, Snapshot};
use crate::{
    clarification::withdrawal::ReviewStatus,
    provider::Usage,
    runtime::{
        DraftChoice, DraftOptions, RewindOrigin, RoundRecoveryAction, RoundRecoveryReview, Session,
    },
    skills::Catalog,
    workspace::Document,
};
use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Margin, Position, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, Borders, Clear, List, ListItem, ListState, Paragraph, Scrollbar,
        ScrollbarOrientation, ScrollbarState,
    },
};
use std::{
    collections::BTreeMap,
    ops::Range,
    time::{Duration, Instant},
};
use unicode_width::UnicodeWidthStr;

pub const TABS: &[(&str, &str)] = &[
    ("📁", "All"),
    ("📋", "BRD"),
    ("🎯", "PRD / REQ"),
    ("📚", "Domain"),
    ("🏗️", "Systems"),
    ("❓", "Questions"),
    ("👥", "People / Schedule"),
    ("🗂️", "Backlog"),
    ("⚠️", "Progress / Risk"),
    ("✅", "Verification"),
    ("🤖", "Agent Runs"),
];
pub(super) fn help() -> String {
    let commands = super::completion::SPECS
        .iter()
        .map(|s| s.usage())
        .collect::<Vec<_>>()
        .join(", ");
    HELP.replace("{registered_commands}", &commands)
}
pub const HELP: &str = "# PM Agent\n\nF2 switches Browse / Chat. F1 opens help. Ctrl+Q exits when idle.\n\n## Browse\nAlt+1…9 selects a category; Alt+0 lists all categories. Alt+Left/Right cycles categories.\nEnter opens the selected document; Esc returns to the list. F3 collapses the list; F4 maximizes the document. F6 toggles emoji.\nTab switches focus. PgUp/PgDn scroll. Mouse wheel scrolls the pointed pane; drag the right scrollbar. Right-click opens actions. Click a document link or use L to open it in Files. Tab moves between panes. In Files, Left/Right switch tabs, Delete closes the current tab and Esc returns to Browse. P shows properties. O opens the original in the desktop application. R refreshes immediately. Local knowledge files also refresh automatically every two seconds; drafts are retained and changed inputs require a new preview. E edits supported project fields; N creates a PBI, risk or decision. F5 or Planning opens the local planning view: 1 Schedule, 2 Capacity, 3 Signals; M proposes an iteration move; S opens planning scenarios; P/I/A edit allocations, iterations and forecast date; R refreshes; Esc returns. F7 or Delivery opens Changes, UAT, Releases and Benefits: 1-4/Alt+1-4 select tabs, N creates a draft, E edits, O opens the document, R refreshes, Enter focuses details, Esc returns.\n\nF8 or the document context menu opens Impact and Compare. Use 1 for references, 2 for baseline diff, 3 for source diff and 4 for change review. In change review, select an approved baseline and press Enter to compare the active document. O opens the document, R rechecks the selection, F4 maximizes and Esc returns. Changed project inputs clear results. Source comparisons use captured snapshots only.

F11 opens Recovery: Alt+1/2/3 or mouse selects Backup/Check/Restore. Enter absolute paths; Tab selects fields and session inclusion. Ctrl+S reviews, then Ctrl+S executes writes. Esc/right-click backs out or requests cancellation. Unsent Chat input is preserved.\n\nF10 opens Materials: Enter/R checks the selected Vault asset and extracted text; 1/2/3/4 switch Overview/Text/Evidence/Reviews; V starts a review, E edits a draft; O opens a rechecked asset, N opens the current note, [/] cycle claims, F4 maximizes.\n\nF12 in paused Chat opens the clarification form or reviews an interrupted withdrawal. Drag question text or double-click a word to copy. Open a document beside the answer form. Click a pane or press F3 to switch focus. Esc in the answer pane returns to Chat and keeps Files open; Esc in Files returns to the form. Narrow terminals show one pane at a time. F7 reviews what can continue. Ctrl+D defers an item, Ctrl+U marks it for withdrawal and Ctrl+S submits the round. F9 opens Questions: scope, affected files, recorded answers and resolution checks. Enter focuses details; Esc returns; O opens the note; R refreshes.\n\n## Editing\nEnter/Tab edits fields; lists use one value per line. Use left/right to select enum values. Ctrl+S reviews changes, then Ctrl+S saves the reviewed result. Esc reverts the active field or returns from preview. Ctrl+D discards with confirmation.\n\n## Chat\nType immediately. Enter sends; Alt+Enter, Shift+Enter or Ctrl+J inserts a newline. Multiline paste never submits.\nThe conversation follows the latest output by default. Page Up or the mouse wheel scrolls back and pauses following; Back to bottom appears below the conversation. Esc, clicking the hint or scrolling to the bottom resumes following without cancelling the Agent. Drag to select transcript text or double-click to select a block. Both actions copy the selection. Click a detail heading to expand it. Click a project file link in an Agent reply or file preview to open a tab in the right pane. Drag the divider between Chat and Files to resize the panes. Click a tab or use Ctrl+PgUp/PgDn to switch files. With the pane focused, Tab returns to Chat, Delete closes the selected tab, and Esc hides the pane. F3 toggles the pane. A separate Esc in the input while following cancels an active operation. When tool approval is needed, a picker replaces the input: 1 Allow once, 2 Allow for this conversation, 3 Always allow (global settings), 4 Deny and stop. Use arrows or 1–4 then Enter, or click an option. Esc in the picker denies and stops immediately; the text/image draft is retained. Hold Left/Right to move the cursor. Alt+Left/Right jumps by English word or Chinese sentence. Drag in the composer to select and copy text, or double-click a word or sentence. Ctrl+W deletes the word before the cursor. Ctrl+V pastes a clipboard image or text. /attach PATH loads a local PNG or JPEG. Enter sends pending images. Ctrl+X removes the last image; clicking its chip removes it. Ctrl+C copies selected text or clears the draft when there is no selection. /exit or Ctrl+D with no text, attachment or pending read exits, stopping active work first.\nType / for commands, a leading $ for Skills or @ followed by a project filename or path; arrows select, Tab/Enter or click inserts, Esc closes. Exact /session, /sessions, /resume, /decision-draft and /rewind submit with one Enter. Up/Down at the first/last input line recalls history and restores the draft. With an empty composer and Chat idle, press Esc twice for Rewind. Use Left/Right to select a checkpoint, then Enter to edit. Send the edited input to branch.\nTools, public thinking summaries and notices preview up to three terminal rows when collapsed. Click their headings or Ctrl+T for readable details. A progress row above the input shows the current action and elapsed time; Esc cancels from the input after closing popups or returning to the latest message.\n\n## Commands\n{registered_commands}, /help, /attach PATH, /status, /budget, /goal, /probe [PROFILE], /probe last [PROFILE], /skills, /skills clear, /search [--scope current|history|runs] [--context NAME] [--type TYPE] [--offset N] [--limit N] TEXT, /language [TAG|auto], /pm plan, /session (or /sessions), /delete-session ID, /force-withdraw-question PATH or --all (review this Chat’s open questions), /rewind, /continue, /steer TEXT, /continue-independent, /decision-draft [create|revise|revise-only QUESTION_ID DRAFT_PATH], /answer QUESTION-ID TEXT, /confirm-answer, /cancel-answer, /questionnaire export PATH, /questionnaire import PATH, /approve, /deny, /discard-pending, /recover-questions, /new, /exit, /quit.\n/decision-draft opens pending drafts in this Chat. Enter or click requests a reviewed preview. Esc closes without a request.\n/resume opens saved sessions when no ID is supplied. Use arrows or the wheel to select. Enter or click loads. Delete, Backspace (Mac Delete), right-click or Control-click on a row, or clicking Delete selected opens deletion review. Esc closes.\n/budget shows configured session limits and saved request usage without a model request.\n/probe explicitly sends up to three synthetic requests (service charges may apply); /probe last reads local observations. Use a leading $skill-name to explicitly enable a project Skill. Answers and Continue keep task Skills. A fresh task uses its own selection or the stage default. Context values come only from the service; missing values remain unavailable.";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Browse,
    Chat,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Focus {
    Documents,
    Content,
    Composer,
    Transcript,
    ProjectFile,
}

struct TranscriptClick {
    at: Instant,
    point: Position,
    row: usize,
    text: String,
}

struct ComposerDrag {
    cell: Cell,
    point: Position,
    moved: bool,
}

struct Rewind {
    indices: Vec<usize>,
    selected: usize,
    preview: Transcript,
    reading_position: (usize, bool),
    error: Option<String>,
}
#[derive(Debug, PartialEq)]
pub enum Command {
    Recovery,
    CloseRecovery,
    RecoveryJob(super::recovery::Job),
    None,
    Submit(String),
    DecisionDraft(Box<DraftChoice>),
    ResumeSession(String),
    ReviewSessionDeletion(String),
    DeleteSession(crate::session_delete::Review),
    ForceWithdrawQuestion(crate::clarification::force_withdrawal::Review),
    ForceWithdrawSession(crate::clarification::force_withdrawal::SessionReview),
    EditCheckpoint(usize),
    Steer {
        turn_id: String,
        input: String,
    },
    Approve(super::approval_prompt::Selection),
    Cancel,
    Quit,
    Refresh,
    Open(String),
    OpenProjectLink {
        target: String,
        source: Option<String>,
    },
    Skills,
    RefreshSkills,
    PasteClipboard,
    AttachImage(String),
    CopyText(String),
    Edit(String),
    New(String),
    ReviewEdit,
    SaveEdit,
    CloseEdit,
    Planning,
    ClosePlanning,
    OpenScenarios,
    CloseScenarios,
    LoadScenario(String),
    ReviewScenario {
        comparison: String,
        scenario: String,
    },
    ApplyScenario {
        comparison: String,
        scenario: String,
        review: String,
    },
    Delivery,
    CloseDelivery,
    Questions,
    CloseQuestions,
    OpenRound,
    OpenRoundAnswers,
    ConfirmRoundRecovery(RoundRecoveryReview, RoundRecoveryAction),
    Questionnaire(&'static str, String),
    SendRound(Vec<crate::runtime::RoundReply>),
    Materials,
    CloseMaterials,
    MaterialInspect(String),
    MaterialReview {
        id: String,
        hash: String,
    },
    MaterialOpen {
        id: String,
        note_hash: String,
        sha256: String,
    },
    Inspect(crate::inspection::Request),
    CloseInspection,
    Read(String),
    Schedule {
        path: String,
        hash: String,
        sprint: Option<i64>,
    },
}
#[derive(Clone)]
enum Choice {
    Recovery,
    Materials,
    Inspect,
    Delivery,
    Questions,
    Planning,
    Edit,
    New(&'static str),
    Category(usize),
    Collapse,
    Maximize,
    Open,
    Properties,
    Links,
    Link(String),
    Reference,
    Latest,
    Skills,
    Skill(String),
    ConfirmProvider(super::TransferChoice),
    RestoreRewindSkills(Vec<String>),
    DecisionDraft(Box<DraftChoice>),
    ResumeSession(String),
    DeleteSession(crate::session_delete::Review),
    ForceWithdrawQuestion(crate::clarification::force_withdrawal::Review),
    ForceWithdrawSession(crate::clarification::force_withdrawal::SessionReview),
    OpenRoundAnswers,
    ConfirmRoundRecovery(RoundRecoveryReview, RoundRecoveryAction),
    None,
}
struct Menu {
    title: String,
    rows: Vec<(String, Choice)>,
    selected: usize,
    offset: usize,
    area: Rect,
    delete_button: Rect,
}
impl Menu {
    fn is_session_picker(&self) -> bool {
        matches!(self.rows.first(), Some((_, Choice::ResumeSession(_))))
    }

    fn row_at(&self, point: Position) -> Option<usize> {
        let inner = self.area.inner(Margin::new(1, 1));
        inner
            .contains(point)
            .then(|| self.offset + usize::from(point.y - inner.y))
    }

    fn session_to_delete(&self, index: usize) -> Option<String> {
        match self.rows.get(index).map(|(_, choice)| choice) {
            Some(Choice::ResumeSession(id)) => Some(id.clone()),
            _ => None,
        }
    }

    fn uses_saved_state(&self) -> bool {
        self.rows.iter().any(|(_, choice)| {
            matches!(
                choice,
                Choice::ResumeSession(_)
                    | Choice::DecisionDraft(_)
                    | Choice::DeleteSession(_)
                    | Choice::ForceWithdrawQuestion(_)
                    | Choice::ForceWithdrawSession(_)
                    | Choice::ConfirmRoundRecovery(..)
            )
        })
    }
}

fn session_label(id: &str, updated: &str) -> String {
    let time = chrono::DateTime::parse_from_rfc3339(updated)
        .map(|time| {
            time.with_timezone(&chrono::Utc)
                .format("%Y-%m-%d %H:%M:%S UTC")
                .to_string()
        })
        .unwrap_or_else(|_| updated.to_owned());
    format!("{id}  ·  {time}")
}

#[derive(Default)]
struct Regions {
    files_toggle: Rect,
    recovery: Rect,
    delivery: Rect,
    planning: Rect,
    browse: Rect,
    chat: Rect,
    categories: Vec<(Rect, usize)>,
    more: Rect,
    list: Rect,
    content: Rect,
    composer: Rect,
    image_buttons: Vec<(Rect, usize)>,
    transcript: Rect,
    back_to_bottom: Rect,
    status: Rect,
    collapse: Rect,
    maximize: Rect,
    bar: Rect,
}
pub(super) enum Panel {
    Workspace,
    Recovery(super::recovery::Recovery),
    Inspector(super::inspection::Inspector),
    Materials(super::materials::Materials),
    Questions(super::questions::Questions),
    Delivery(super::delivery::Delivery),
    Planner(Box<super::planner::Planner>),
}

// A form borrows focus while the underlying panel retains its selection and scroll.
enum Foreground<'a> {
    Form(&'a mut super::form::Form),
    Panel(&'a mut Panel),
}

pub struct App {
    pub(super) panel: Panel,
    project_files: super::project_link::Files,
    inactive_files: super::project_link::Files,
    browse_link_press: Option<(Position, String, String)>,
    pub(super) form: Option<super::form::Form>,
    pub(super) answer_correction: Option<crate::clarification::correction::Review>,
    pub(super) answer_form: Option<super::answer_form::AnswerForm>,
    pub docs: Snapshot,
    pub tab: usize,
    pub selected: usize,
    pub scroll: usize,
    pub filter: String,
    filtered_paths: Vec<String>,
    query: Query,
    pub input: Editor,
    pub(super) attachments: Vec<crate::chat_images::Image>,
    pub(super) draft_read_pending: bool,
    draft_read_generation: u64,
    copy_feedback: Option<(Instant, String)>,
    pub output: String,
    pub(super) messages: Transcript,
    pub(super) approval: Option<super::approval_prompt::Prompt>,
    pub(super) history: History,
    answer_choices: Vec<completion::Item>,
    completions: Vec<completion::Item>,
    completion: Option<Popup>,
    dismissed_completion: Option<(String, usize)>,
    chat_headers: Vec<(usize, usize)>,
    pub status: String,
    pub(super) refresh_status: String,
    pub(super) refresh_error: Option<String>,
    pub session: Option<Session>,
    pub stage: String,
    /// Override the configured default for new sessions in this TUI.
    pub response_language: Option<Option<String>>,
    pub busy: bool,
    pub(super) active_turn: Option<crate::steering::Turn>,
    pub(super) queued_correction: Option<(String, String)>,
    pub(super) progress: Progress,
    pub model: String,
    pub usage: Option<Usage>,
    pub mode: Mode,
    pub focus: Focus,
    collapsed: bool,
    maximized: bool,
    restore_scroll: Option<usize>,
    icons: bool,
    browser_focus: Focus,
    bookmarks: BTreeMap<usize, (usize, usize)>,
    list_state: ListState,
    transcript_scroll: usize,
    pending_session_list: Option<usize>,
    selection: Option<Selection>,
    transcript_click: Option<TranscriptClick>,
    selected_block: Option<BlockSelection>,
    rewind_esc: Option<(Instant, (usize, bool))>,
    rewind: Option<Rewind>,
    pub(super) rewind_draft: Option<RewindOrigin>,
    pub(super) rewind_skills: Vec<String>,
    pub(super) confirmed_transfer: Option<super::TransferChoice>,
    chat_rows: [Rect; 4],
    follow: bool,
    regions: Regions,
    menu: Option<Menu>,
    dragging: bool,
    document: Rendered,
    transcript: Rendered,
    doc_cache: (String, usize),
    chat_cache: (usize, usize),
    editor_offset: usize,
    composer_drag: Option<ComposerDrag>,
    composer_selection: Option<Range<usize>>,
    composer_click: Option<(Instant, Range<usize>)>,
}
impl App {
    pub fn new(docs: impl Into<Snapshot>) -> Self {
        Self {
            panel: Panel::Workspace,
            project_files: super::project_link::Files::default(),
            inactive_files: Default::default(),
            browse_link_press: None,
            form: None,
            answer_correction: None,
            answer_form: None,
            docs: docs.into(),
            tab: 0,
            selected: 0,
            scroll: 0,
            filter: String::new(),
            filtered_paths: vec![],
            query: Query::default(),
            input: Editor::default(),
            attachments: vec![],
            draft_read_pending: false,
            draft_read_generation: 0,
            copy_feedback: None,
            output: String::new(),
            messages: Transcript::default(),
            approval: None,
            history: History::default(),
            answer_choices: vec![],
            completions: vec![],
            completion: None,
            dismissed_completion: None,
            chat_headers: vec![],
            status: "Ready — browsing is local".into(),
            refresh_status: "Automatic file refresh enabled (2s polling)".into(),
            refresh_error: None,
            session: None,
            stage: "workflow".into(),
            response_language: None,
            busy: false,
            active_turn: None,
            queued_correction: None,
            progress: Progress::default(),
            model: "not configured".into(),
            usage: None,
            mode: Mode::Browse,
            focus: Focus::Documents,
            collapsed: false,
            maximized: false,
            restore_scroll: None,
            icons: true,
            browser_focus: Focus::Documents,
            bookmarks: BTreeMap::new(),
            list_state: ListState::default(),
            transcript_scroll: 0,
            pending_session_list: None,
            selection: None,
            transcript_click: None,
            selected_block: None,
            rewind_esc: None,
            rewind: None,
            rewind_draft: None,
            rewind_skills: vec![],
            confirmed_transfer: None,
            chat_rows: [Rect::default(); 4],
            follow: true,
            regions: Regions::default(),
            menu: None,
            dragging: false,
            document: Rendered::default(),
            transcript: Rendered::default(),
            doc_cache: (String::new(), 0),
            chat_cache: (0, 0),
            editor_offset: 0,
            composer_drag: None,
            composer_selection: None,
            composer_click: None,
        }
    }
    pub fn visible(&self) -> Vec<&Document> {
        self.visible_in(self.tab)
    }
    fn visible_in(&self, tab: usize) -> Vec<&Document> {
        let docs: Box<dyn Iterator<Item = &Document>> = if self.filter.is_empty() {
            Box::new(self.docs.iter())
        } else {
            Box::new(self.filtered_paths.iter().filter_map(|p| self.docs.get(p)))
        };
        docs.filter(|d| tab == 0 || !d.path.starts_with("80_Templates/"))
            .filter(|d| match tab {
                1 => d.kind == "brd" || d.path.starts_with("04_Requirements/BRD"),
                2 => {
                    matches!(d.kind.as_str(), "prd" | "requirement")
                        || d.path.starts_with("04_Requirements/PRD")
                        || d.path.starts_with("04_Requirements/Items")
                }
                3 => d.path.starts_with("02_Domain") || d.path == "CONTEXT-MAP.md",
                4 => d.path.starts_with("03_Systems"),
                5 => d.kind == "question",
                6 => d.path.starts_with("06_Delivery"),
                7 => d.path.starts_with("05_Backlog"),
                8 => {
                    d.path.starts_with("07_Decisions")
                        || d.path.starts_with("09_Operations")
                        || d.path.contains("Status")
                }
                9 => d.path.starts_with("08_Verification"),
                10 => crate::retrieval::is_run(d),
                _ => true,
            })
            .skip(if self.filter.is_empty() {
                0
            } else {
                self.query.offset
            })
            .take(if self.filter.is_empty() {
                usize::MAX
            } else {
                self.query.page_size().expect("validated search")
            })
            .collect()
    }
    pub fn selected_path(&self) -> Option<String> {
        self.visible().get(self.selected).map(|d| d.path.clone())
    }
    pub(super) fn set_filter(&mut self, text: &str) -> anyhow::Result<()> {
        self.query = Query::terminal(text)?;
        self.filter = text.to_owned();
        self.refresh_filter();
        self.selected = 0;
        let displayed = self.visible().len();
        self.status = format!(
            "Search returned {displayed} in this category at offset {}. Use --offset to page or /search to clear.",
            self.query.offset
        );
        Ok(())
    }
    fn refresh_filter(&mut self) {
        self.filtered_paths.clear();
        if self.filter.is_empty() {
            return;
        }
        self.filtered_paths = self
            .docs
            .matches(&self.query)
            .into_iter()
            .map(|d| d.path.clone())
            .collect();
    }
    pub(super) fn replace_documents(&mut self, docs: impl Into<Snapshot>) {
        let selected = self.selected_path();
        let bookmarks = self
            .bookmarks
            .iter()
            .map(|(tab, (n, scroll))| {
                (
                    *tab,
                    self.visible_in(*tab).get(*n).map(|d| d.path.clone()),
                    *scroll,
                )
            })
            .collect::<Vec<_>>();
        self.docs = docs.into();
        self.refresh_filter();
        self.selected = selected
            .as_ref()
            .and_then(|path| self.visible().iter().position(|d| &d.path == path))
            .unwrap_or(0);
        if self.selected_path() != selected {
            self.scroll = 0;
            self.restore_scroll = None;
            self.list_state = ListState::default();
        }
        for (tab, path, scroll) in bookmarks {
            let n = path.and_then(|p| self.visible_in(tab).iter().position(|d| d.path == p));
            self.bookmarks
                .insert(tab, (n.unwrap_or(0), if n.is_some() { scroll } else { 0 }));
        }
        // Properties, links and context actions are snapshots of the old record.
        // Close them rather than keep stale choices attached to a new selection.
        if self
            .menu
            .as_ref()
            .is_some_and(|menu| !menu.uses_saved_state())
        {
            self.menu = None;
        }
        self.doc_cache = (String::new(), 0);
    }
    pub(super) fn read_document(&mut self, path: &str) {
        if !self.docs.iter().any(|d| d.path == path) {
            if let Panel::Inspector(i) = &mut self.panel {
                i.message = "Document is no longer available; R rechecks the project".into();
            }
            if let Panel::Planner(p) = &mut self.panel {
                p.message = "Document is no longer available; refresh the planning view".into();
            }
            if let Panel::Delivery(d) = &mut self.panel {
                d.message = "Document is no longer available; refresh the delivery view".into();
            }
            return;
        }
        self.panel = Panel::Workspace;
        self.tab = 0;
        self.filter.clear();
        self.selected = self
            .visible()
            .iter()
            .position(|d| d.path == path)
            .unwrap_or(0);
        self.scroll = 0;
        self.focus = Focus::Content;
    }
    pub fn append(&mut self, text: &str) {
        self.messages.delta(Kind::Assistant, text);
        self.project_output(text);
    }
    fn project_output(&mut self, text: &str) {
        self.output.push_str(text);
        // Keep a bounded display projection; complete history stays in the session database.
        if self.output.len() > 200_000 {
            let mut cut = self.output.len() - 150_000;
            while !self.output.is_char_boundary(cut) {
                cut += 1;
            }
            self.output.drain(..cut);
            self.output.insert_str(
                0,
                "Earlier display text omitted; session history remains saved.\n\n",
            );
        }
        self.chat_cache = (0, 0);
    }
    pub fn notice(&mut self, text: &str) {
        self.status = text.lines().next().unwrap_or("").into();
        let kind = if text.starts_with("Failed:")
            || text.starts_with("Error:")
            || text.starts_with("NeedsReconciliation:")
            || text.starts_with("Input was not accepted;")
        {
            Kind::Error
        } else {
            Kind::Activity
        };
        // Exact approval arguments remain readable, without a raw JSON envelope.
        let display = if text.starts_with("Approval required:") {
            text.split_once('\n').and_then(|(heading, data)| {
                serde_json::from_str::<serde_json::Value>(data)
                    .ok()
                    .map(|value| format!("{heading}\n{}", tool_display::describe(&value)))
            })
        } else {
            None
        };
        self.messages
            .push(kind, &self.status, display.as_deref().unwrap_or(text));
        self.project_output(text);
    }
    pub(super) fn user_message(&mut self, text: &str) {
        self.append_user_message(text, std::iter::empty());
    }

    fn append_user_message<'a>(&mut self, text: &str, labels: impl Iterator<Item = &'a str>) {
        let mut body = text.to_string();
        for (i, label) in labels.enumerate() {
            body.push_str(&format!("\n\n[Image {} · {label}]", i + 1));
        }
        self.messages.push(Kind::User, "You", &body);
        self.project_output(text);
    }
    pub(super) fn provider_event(&mut self, event: crate::provider::Event) {
        match event {
            crate::provider::Event::Progress { message, .. } => self.progress.update(message),
            crate::provider::Event::Execution(status) => self.progress.observe(status),
            crate::provider::Event::ContextCompacted(report) => self.notice(&format!(
                "Model context compacted. {} older items remain in local history.",
                report.archived_items,
            )),
            crate::provider::Event::Steering(feedback) => {
                self.messages.boundary();
                let turn_id = match &feedback {
                    crate::steering::Feedback::Applied { receipt } => Some(&receipt.turn_id),
                    crate::steering::Feedback::Deferred { turn_id, .. } => Some(turn_id),
                    crate::steering::Feedback::Rejected { .. } => None,
                };
                if self
                    .queued_correction
                    .as_ref()
                    .is_some_and(|(expected, _)| Some(expected) == turn_id)
                {
                    self.queued_correction = None;
                }
                match feedback {
                    crate::steering::Feedback::Applied { .. } => {
                        self.notice("Correction applied. Earlier model output may be superseded.");
                    }
                    crate::steering::Feedback::Deferred { .. } => {
                        self.notice(
                            "Correction saved. Reconcile the dispatched tool before continuing.",
                        );
                    }
                    crate::steering::Feedback::Rejected { reason } => self.notice(&reason),
                }
            }
            crate::provider::Event::InputAccepted { text, images } => {
                if let Some(text) = text {
                    self.append_user_message(&text, images.iter().map(|(_, label)| label.as_str()));
                }
                self.attachments
                    .retain(|image| !images.iter().any(|(id, _)| id == &image.id));
                self.rewind_draft = None;
            }
            crate::provider::Event::SessionForked(session) => {
                self.resume_chat(&session);
                self.session = Some(*session);
                self.notice("Conversation branched from the selected checkpoint.");
            }
            crate::provider::Event::Text(text) => {
                self.progress.update("Writing response");
                self.append(&text);
            }
            crate::provider::Event::ReplaceText { text, .. } => {
                self.notice("Correction from completed response");
                self.append(&text);
            }
            crate::provider::Event::Reasoning(text) => {
                self.progress.update("Processing model response");
                self.messages.delta(Kind::Reasoning, &text);
            }
            crate::provider::Event::Tool {
                call,
                state,
                result,
            } => {
                if result.is_some() {
                    self.progress.update("Processing tool results");
                } else {
                    self.progress.update(tool_display::action(&call));
                }
                self.messages
                    .tool(&call, &state.to_string(), result.as_deref());
            }
            crate::provider::Event::Notice(text) => self.notice(&text),
            crate::provider::Event::Usage(usage) => {
                if usage.is_none() {
                    self.messages.boundary();
                }
                self.usage = usage;
            }
        }
    }
    pub(super) fn start_operation(&mut self) {
        self.busy = true;
        self.progress.start();
        self.refresh_completion();
    }
    pub(super) fn finish_steering(&mut self) {
        if let Some(turn) = self.active_turn.take() {
            turn.close();
        }
        if let Some((_, input)) = self.queued_correction.take() {
            if self.input.text.is_empty() {
                self.input.insert(&input);
            }
            self.notice("Correction was not accepted before the turn ended. Text remains in Chat.");
        }
        self.refresh_completion();
    }
    pub(super) fn update_approval(&mut self, session: &Session) {
        self.approval = if matches!(
            session.status,
            crate::runtime::Status::WaitingApproval | crate::runtime::Status::WaitingDraftReview
        ) {
            session.pending.first().map(|call| {
                super::approval_prompt::Prompt::new(
                    session.id.clone(),
                    call.clone(),
                    session
                        .draft_preview
                        .as_ref()
                        .map(|preview| preview.id.clone()),
                )
            })
        } else {
            None
        };
        if self.approval.is_some() {
            self.dismiss_completion();
            self.menu = None;
        }
    }
    pub(super) fn finish_session(&mut self, session: Session) {
        self.progress.session(&session.status);
        self.messages.sync_tools(&session);
        self.messages.boundary();
        self.status = super::question_hint(&session)
            .unwrap_or_else(|| format!("{:?} — session {}", session.status, session.id));
        if let Some(goal) = &session.goal {
            self.status.push_str(if goal.is_active() {
                " · Goal active"
            } else {
                " · Goal completion recorded"
            });
        }
        self.usage = session.usage.clone();
        self.update_approval(&session);
        self.session = Some(session);
    }
    fn approval_command(&mut self, decision: crate::approval::Decision) -> Command {
        let prompt = self.approval.take().unwrap();
        self.menu = None;
        Command::Approve(super::approval_prompt::Selection {
            session_id: prompt.session_id,
            call: prompt.call,
            decision,
            preview_id: prompt.preview_id,
        })
    }
    pub(super) fn start_draft_read(&mut self) -> u64 {
        self.draft_read_pending = true;
        self.draft_read_generation = self.draft_read_generation.wrapping_add(1);
        self.draft_read_generation
    }
    fn discard_draft_read(&mut self) {
        self.draft_read_pending = false;
        self.draft_read_generation = self.draft_read_generation.wrapping_add(1);
    }
    pub(super) fn finish_draft_read(
        &mut self,
        generation: u64,
        result: anyhow::Result<crate::chat_images::ClipboardContent>,
    ) {
        if generation != self.draft_read_generation {
            return;
        }
        self.draft_read_pending = false;
        match result {
            Ok(crate::chat_images::ClipboardContent::Image(image)) => {
                if self.attachments.len() >= crate::chat_images::MAX_IMAGES {
                    self.status =
                        "Four images are already attached; remove one before adding another".into();
                } else {
                    self.status = format!(
                        "Image attached · {} · Enter sends · Ctrl+X removes the last image",
                        image.label()
                    );
                    self.attachments.push(image);
                    self.dismiss_completion();
                }
            }
            Ok(crate::chat_images::ClipboardContent::Text(text)) => {
                self.input.insert(&text);
                self.history.edited();
                self.refresh_completion();
            }
            Err(e) => self.notice(&format!("Error: {}", crate::diagnostics::format_error(&e))),
        }
    }
    pub(super) fn finish_copy(&mut self, result: anyhow::Result<()>) {
        let message = match result {
            Ok(()) => "Copied to clipboard".into(),
            Err(error) => format!("Copy failed · {error:#}"),
        };
        if let Some(form) = self.answer_form.as_mut().filter(|f| f.visible) {
            form.message = message.clone();
        }
        self.copy_feedback = Some((Instant::now() + Duration::from_secs(4), message));
    }
    pub(super) fn tick_chat(&mut self, now: Instant) -> bool {
        let mut dirty = self.progress.tick(now);
        if self
            .copy_feedback
            .as_ref()
            .is_some_and(|(end, _)| now >= *end)
        {
            self.copy_feedback = None;
            self.selected_block = None;
            dirty = true;
        }
        dirty
    }
    pub(super) fn reset_chat(&mut self) {
        if self.mode == Mode::Chat {
            self.project_files = Default::default();
        } else {
            self.inactive_files = Default::default();
        }
        if self.mode == Mode::Chat && self.focus == Focus::ProjectFile {
            self.focus = Focus::Composer;
        }
        self.discard_draft_read();
        self.clear_composer_selection();
        self.selection = None;
        self.transcript_click = None;
        self.selected_block = None;
        self.rewind_esc = None;
        self.rewind = None;
        self.rewind_draft = None;
        self.rewind_skills.clear();
        self.confirmed_transfer = None;
        self.copy_feedback = None;
        self.output.clear();
        self.messages = Transcript::default();
        self.approval = None;
        self.progress = Progress::default();
        self.chat_cache = (usize::MAX, 0);
        self.follow = true;
        self.transcript_scroll = 0;
        self.pending_session_list = None;
    }
    pub(super) fn resume_chat(&mut self, session: &Session) {
        self.reset_chat();
        self.messages = Transcript::from_session(session);
        self.progress.session(&session.status);
        self.update_approval(session);
        for item in &session.history {
            if item["role"] == "user" {
                self.history.remember(&transcript::message_text(item));
            }
        }
    }
    pub(super) fn clear_skills(&mut self) {
        self.completions.clear();
        self.refresh_completion();
    }

    pub(super) fn open_rewind(&mut self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.busy,
            "A Chat operation is active. Wait for it to finish before opening Rewind."
        );
        anyhow::ensure!(
            self.rewind_draft.is_none(),
            "A rewind edit is already open. Send it to branch or press Esc to discard the edit."
        );
        anyhow::ensure!(
            !self.draft_read_pending,
            "A clipboard or attachment read is pending. Wait for it to finish."
        );
        anyhow::ensure!(
            self.input.text.is_empty() && self.attachments.is_empty(),
            "The composer contains unsent text or attachments. Save your draft elsewhere or send it before opening Rewind."
        );
        let session = self.session.as_ref().ok_or_else(|| {
            anyhow::anyhow!(
                "No saved Chat is open. Use /resume to choose a session, or send a first message."
            )
        })?;
        session.check_rewind()?;
        let indices = session
            .history
            .iter()
            .enumerate()
            .filter_map(|(index, _)| session.rewind_prompt(index).map(|_| index))
            .collect::<Vec<_>>();
        let selected = indices
            .len()
            .checked_sub(1)
            .ok_or_else(|| anyhow::anyhow!("This session has no submitted messages to rewind"))?;
        let reading_position = self
            .rewind_esc
            .take()
            .map_or((self.transcript_scroll, self.follow), |(_, position)| {
                position
            });
        self.rewind = Some(Rewind {
            preview: Transcript::rewind_preview(session, indices[selected]),
            indices,
            selected,
            reading_position,
            error: None,
        });
        self.chat_cache = (usize::MAX, 0);
        Ok(())
    }

    fn close_rewind(&mut self) {
        if let Some(rewind) = self.rewind.take() {
            (self.transcript_scroll, self.follow) = rewind.reading_position;
            self.chat_cache = (usize::MAX, 0);
        }
    }

    pub(super) fn rewind_error(&mut self, error: String) {
        if let Some(rewind) = &mut self.rewind {
            rewind.error = Some(error);
        }
    }

    pub(super) fn edit_checkpoint(
        &mut self,
        origin: RewindOrigin,
        text: &str,
        images: Vec<crate::chat_images::Image>,
    ) {
        self.close_rewind();
        self.focus = Focus::Composer;
        self.input.insert(text);
        self.attachments = images;
        self.history.edited();
        self.rewind_draft = Some(origin);
        self.dismiss_completion();
    }

    fn rewind_key(&mut self, key: KeyEvent) -> Command {
        let rewind = self.rewind.as_mut().unwrap();
        match key.code {
            KeyCode::Esc => self.close_rewind(),
            KeyCode::Enter => return Command::EditCheckpoint(rewind.indices[rewind.selected]),
            KeyCode::Left | KeyCode::Right => {
                let next = if key.code == KeyCode::Left {
                    rewind.selected.saturating_sub(1)
                } else {
                    (rewind.selected + 1).min(rewind.indices.len() - 1)
                };
                if next != rewind.selected {
                    rewind.selected = next;
                    rewind.error = None;
                    rewind.preview = Transcript::rewind_preview(
                        self.session.as_ref().unwrap(),
                        rewind.indices[next],
                    );
                    self.chat_cache = (usize::MAX, 0);
                }
            }
            _ => {}
        }
        Command::None
    }
    pub(super) fn update_skills(&mut self, catalog: &Catalog) {
        self.completions = completion::skills(catalog);
        self.refresh_completion();
    }
    pub(super) fn refresh_answer_choices(&mut self, workspace: &crate::workspace::Workspace) {
        if completion::answer_argument(&self.input).is_none() {
            self.answer_choices.clear();
            return;
        }
        let mut items = Vec::new();
        if let Some(session) = self.session.as_ref().filter(|_| !self.busy)
            && let Ok(records) = crate::records::Records::load(workspace)
        {
            for doc in &records.active {
                if doc.metadata["session_id"] != session.id
                    && !session.questions.iter().any(|q| q.path == doc.path)
                {
                    continue;
                }
                if let Some(correctable) = session.answer_option(&records, doc)
                    && let Some(id) = &doc.id
                {
                    let label = if correctable {
                        "Answered · preview correction"
                    } else {
                        "Open"
                    };
                    items.push(completion::Item {
                        value: id.clone(),
                        description: format!("{label} · {}", doc.title),
                    });
                }
            }
        }
        if items != self.answer_choices {
            self.answer_choices = items;
            self.refresh_completion();
        }
    }
    fn refresh_completion(&mut self) {
        let signature = (self.input.text.clone(), self.input.cursor);
        let previous = self.completion.take();
        self.completion = if self.mode == Mode::Chat
            && self.focus == Focus::Composer
            && self.menu.is_none()
            && self.approval.is_none()
            && self.composer_drag.is_none()
            && self.composer_selection.is_none()
            && self.dismissed_completion.as_ref() != Some(&signature)
        {
            if let Some(mut popup) = completion::suggest_file(&self.input) {
                if let Some(previous) = previous.filter(|p| {
                    p.file_query == popup.file_query && p.file_usage == popup.file_usage
                }) {
                    popup.items = previous.items;
                    popup.selected = previous.selected;
                    popup.offset = previous.offset;
                    popup.file_searching = previous.file_searching;
                }
                Some(popup)
            } else if self.rewind_draft.is_none()
                && completion::answer_argument(&self.input).is_some()
            {
                completion::suggest_answer(&self.input, &self.answer_choices)
            } else if self.rewind_draft.is_none() {
                completion::suggest(&self.input, &self.completions, self.active_turn.is_some())
            } else {
                None
            }
        } else {
            None
        };
    }
    pub(super) fn file_usage(&self) -> super::file_argument::Use {
        self.completion
            .as_ref()
            .map_or_else(Default::default, |p| p.file_usage.clone())
    }
    pub(super) fn file_query(&self) -> Option<&str> {
        if self.mode != Mode::Chat
            || self.focus != Focus::Composer
            || self.menu.is_some()
            || self.approval.is_some()
            || self.rewind.is_some()
            || self.form.is_some()
            || self.answer_form.as_ref().is_some_and(|form| form.visible)
            || !matches!(self.panel, Panel::Workspace)
        {
            return None;
        }
        self.completion
            .as_ref()?
            .file_query
            .as_deref()
            .filter(|query| !query.is_empty())
    }
    pub(super) fn finish_file_search(&mut self, query: &str, items: Vec<completion::Item>) -> bool {
        if self.file_query() != Some(query) {
            return false;
        }
        let popup = self.completion.as_mut().unwrap();
        popup.items = items;
        popup.selected = 0;
        popup.offset = 0;
        popup.file_searching = false;
        true
    }
    fn dismiss_completion(&mut self) {
        self.completion = None;
        self.dismissed_completion = Some((self.input.text.clone(), self.input.cursor));
    }
    fn accept_completion(&mut self) {
        if let Some(popup) = self.completion.take() {
            popup.insert(&mut self.input);
        }
        self.history.edited();
        self.dismiss_completion();
        if self.input.text == "/answer " {
            self.dismissed_completion = None;
            self.refresh_completion();
        }
    }
    pub fn usage_text(&self) -> String {
        match &self.usage {
            Some(u) => format!(
                "Context input: {} | output: {} | total: {} (service)",
                u.input_tokens
                    .map(|n| n.to_string())
                    .unwrap_or("not provided".into()),
                u.output_tokens
                    .map(|n| n.to_string())
                    .unwrap_or("not provided".into()),
                u.total_tokens
                    .map(|n| n.to_string())
                    .unwrap_or("not provided".into())
            ),
            None => "Context: not provided".into(),
        }
    }
    pub fn status_details(&self) -> String {
        let mut details = format!(
            "# Session\n\nModel: {}\n\nState: {}\n\nSession: {}\n\nResponse language: {}\n\n{}\n\nSelected Skills: {}\n\n{}\n\n{}",
            self.model,
            if self.busy { "running" } else { "idle" },
            self.session
                .as_ref()
                .map(|s| s.id.as_str())
                .unwrap_or("not started"),
            self.session
                .as_ref()
                .map(|s| s
                    .response_language
                    .as_deref()
                    .unwrap_or("auto (user preference)"))
                .unwrap_or("use /language to inspect the new-session default"),
            self.usage_text(),
            self.session
                .as_ref()
                .map(|s| s.selected_skills.join(", "))
                .filter(|s| !s.is_empty())
                .unwrap_or("stage default".into()),
            self.status,
            self.refresh_error
                .as_deref()
                .unwrap_or(&self.refresh_status)
        );
        if let Some(checkpoint) = self
            .session
            .as_ref()
            .and_then(|session| session.context_checkpoint.as_ref())
        {
            details.push_str("\n\n");
            details.push_str(&checkpoint.markdown());
        }
        details
    }
    fn switch(&mut self, mode: Mode) {
        if self.mode == mode {
            return;
        }
        self.menu = None;
        self.selection = None;
        self.close_rewind();
        self.rewind_esc = None;
        self.dismiss_completion();
        if self.mode == Mode::Browse {
            self.browser_focus = self.focus;
        }
        self.project_files.cancel_pointer();
        std::mem::swap(&mut self.project_files, &mut self.inactive_files);
        self.browse_link_press = None;
        self.mode = mode;
        self.focus = if mode == Mode::Chat {
            Focus::Composer
        } else {
            self.browser_focus
        };
    }
    fn category(&mut self, tab: usize) {
        self.bookmarks
            .insert(self.tab, (self.selected, self.scroll));
        self.tab = tab;
        (self.selected, self.scroll) = self.bookmarks.get(&tab).copied().unwrap_or((0, 0));
        self.selected = self.selected.min(self.visible().len().saturating_sub(1));
        self.list_state = ListState::default();
        self.doc_cache = (String::new(), 0);
    }
    fn select(&mut self, n: usize) {
        let n = n.min(self.visible().len().saturating_sub(1));
        if n != self.selected {
            self.selected = n;
            self.scroll = 0;
        }
    }
    fn latest(&mut self) {
        self.follow = true;
        self.pending_session_list = None;
        self.focus = Focus::Composer;
    }
    fn transcript_max_scroll(&self) -> usize {
        self.transcript
            .lines
            .len()
            .saturating_sub(self.regions.transcript.height as usize)
    }
    fn scroll_chat_to(&mut self, position: usize) {
        let max = self.transcript_max_scroll();
        self.transcript_scroll = position.min(max);
        if self.transcript_scroll == max {
            self.latest();
        } else {
            self.follow = false;
        }
    }
    fn popup(&mut self, title: &str, rows: Vec<(String, Choice)>) {
        self.menu = Some(Menu {
            title: title.into(),
            rows,
            selected: 0,
            offset: 0,
            area: Rect::default(),
            delete_button: Rect::default(),
        });
    }
    pub(super) fn review_provider_transfer(&mut self, choice: super::TransferChoice) {
        let endpoint = format!("Destination  {}", choice.transfer.destination);
        let width = self.regions.transcript.width.clamp(10, 88) as usize;
        let mut rows = vec![("Keep saved context local".into(), Choice::None)];
        rows.extend(
            markdown::wrap(vec![Line::raw(endpoint)], width)
                .into_iter()
                .map(|line| (line.to_string(), Choice::None)),
        );
        rows.push((
            "May send saved messages, tool results and images".into(),
            Choice::None,
        ));
        rows.push((
            "Confirm this destination".into(),
            Choice::ConfirmProvider(choice),
        ));
        self.dismiss_completion();
        self.popup("Review Provider destination", rows);
    }

    pub(super) fn review_rewind_skills(&mut self, candidates: Vec<String>) {
        let mut rows = vec![
            ("Continue without suggested Skills".into(), Choice::None),
            (
                "This older checkpoint has no saved Skill selection".into(),
                Choice::None,
            ),
        ];
        rows.extend(
            candidates
                .iter()
                .map(|name| (format!("  ${name}"), Choice::None)),
        );
        rows.push((
            "Use these Skills in the new branch".into(),
            Choice::RestoreRewindSkills(candidates),
        ));
        self.popup("Review earlier Skill mentions", rows);
    }
    pub(super) fn list_sessions(&mut self, sessions: &[(String, String)]) {
        let body = if sessions.is_empty() {
            "No saved sessions.".to_owned()
        } else {
            sessions
                .iter()
                .map(|(id, updated)| session_label(id, updated))
                .collect::<Vec<_>>()
                .join("\n")
        };
        self.pending_session_list = Some(self.messages.push(
            Kind::SessionList,
            "Saved sessions · /resume to load or delete",
            &body,
        ));
        self.project_output(&body);
    }
    pub(super) fn draft_menu(&mut self, options: DraftOptions, zh: bool) {
        for (items, label) in [
            (options.adopted, if zh { "已採用" } else { "Adopted" }),
            (options.blocked, if zh { "無法選取" } else { "Blocked" }),
        ] {
            for item in items {
                self.notice(&format!("{label} · {item}"));
            }
        }
        if options.available.is_empty() {
            self.notice(if zh {
                "此對話沒有可選取的待採用草稿。請確認已在原對話發布決策，或檢查上方狀態。"
            } else {
                "No actionable drafts. Check publication in the originating Chat or review the notices above."
            });
            return;
        }
        let rows = options
            .available
            .into_iter()
            .map(|choice| {
                let file = choice.target().rsplit('/').next().unwrap_or_default();
                let label = format!("{} · {file} · {}", choice.action(), choice.title);
                (
                    transcript::one_line(&label, usize::MAX),
                    Choice::DecisionDraft(Box::new(choice)),
                )
            })
            .collect();
        self.popup(
            if zh {
                "待採用草稿 · ↑↓ 選取 · Enter 請求預覽 · Esc 取消"
            } else {
                "Pending drafts · ↑↓ select · Enter request preview · Esc cancel"
            },
            rows,
        );
    }

    pub(super) fn sessions_menu(&mut self, sessions: Vec<(String, String)>) {
        if sessions.is_empty() {
            self.list_sessions(&sessions);
            return;
        }
        self.popup(
            "Saved sessions · Enter load · Delete/Backspace review · Esc close",
            sessions
                .into_iter()
                .map(|(id, updated)| {
                    (
                        transcript::one_line(&session_label(&id, &updated), usize::MAX),
                        Choice::ResumeSession(id),
                    )
                })
                .collect(),
        );
    }
    pub(super) fn confirm_session_deletion(&mut self, review: crate::session_delete::Review) {
        let mut rows = vec![
            ("Cancel".into(), Choice::None),
            (
                format!(
                    "Delete session and ledger · withdraw {} open question(s)",
                    review.questions.len()
                ),
                Choice::DeleteSession(review.clone()),
            ),
        ];
        if review.pending_answer {
            rows.push((
                "Recover pending answer before deleting this session".into(),
                Choice::None,
            ));
        }
        if let Some(progress) = &review.progress {
            rows.extend(
                progress
                    .withdrawn
                    .iter()
                    .map(|path| (format!("Withdrawn · {path}"), Choice::None)),
            );
            rows.extend(
                progress
                    .changed
                    .iter()
                    .map(|path| (format!("Changed since confirmation · {path}"), Choice::None)),
            );
        }
        rows.extend(
            review
                .questions
                .iter()
                .map(|(path, _)| (format!("Still open · {path}"), Choice::None)),
        );
        self.popup(&format!("Delete {}", review.id), rows);
    }

    pub(super) fn confirm_force_withdraw_session(
        &mut self,
        review: crate::clarification::force_withdrawal::SessionReview,
    ) {
        let count = review.questions.len();
        if count == 0 {
            self.notice("No open questions explicitly owned by this Chat. For a legacy question, review its exact path individually.");
            return;
        }
        let mut rows = vec![("Cancel".into(), Choice::None), (format!("Confirm withdrawal of {count} questions"), Choice::ForceWithdrawSession(review.clone())),
            ("Each original is backed up. Its blocks are released; missing decisions remain unknown.".into(),Choice::None)];
        rows.extend(review.questions.iter().map(|(id, q)| {
            (
                format!("{id} · {}", transcript::one_line(&q.path, usize::MAX)),
                Choice::None,
            )
        }));
        self.popup(
            &format!(
                "Withdraw {count} open questions · Chat {}",
                review.session_id
            ),
            rows,
        );
    }

    pub(super) fn confirm_force_withdrawal(
        &mut self,
        review: crate::clarification::force_withdrawal::Review,
    ) {
        let mut rows = vec![
            ("Cancel".into(), Choice::None),
            (
                "Withdraw question and release its blocks".into(),
                Choice::ForceWithdrawQuestion(review.clone()),
            ),
            (
                transcript::one_line(&review.title, usize::MAX),
                Choice::None,
            ),
            (transcript::one_line(&review.path, usize::MAX), Choice::None),
            (
                format!("Original will be saved to {}", review.backup_path),
                Choice::None,
            ),
        ];
        if let Some(id) = &review.replacement_id {
            rows.push((format!("Replacement question ID · {id}"), Choice::None));
        }
        if review.repair_frontmatter {
            rows.push((
                "Repair the unreadable question properties".into(),
                Choice::None,
            ));
        }
        self.popup("Force-withdraw question", rows);
    }

    pub(super) fn review_round_recovery(&mut self, review: RoundRecoveryReview, can_answer: bool) {
        if let Some(form) = &mut self.answer_form {
            form.visible = false;
        }
        let mut rows = vec![("Back to Chat".into(), Choice::None)];
        if review.can_finish() {
            rows.push((
                "Confirm current withdrawals and finish recovery".into(),
                Choice::ConfirmRoundRecovery(review.clone(), RoundRecoveryAction::Finish),
            ));
        }
        rows.push((
            "Discard remaining withdrawal operations".into(),
            Choice::ConfirmRoundRecovery(review.clone(), RoundRecoveryAction::Discard),
        ));
        if can_answer {
            rows.push(("Review current questions".into(), Choice::OpenRoundAnswers));
        }
        rows.extend(review.questions.iter().map(|q| {
            let label = match q.status {
                ReviewStatus::Withdrawn => "Withdrawn",
                ReviewStatus::EditedAfterWithdrawal => "Withdrawn · edited",
                ReviewStatus::Open => "Still open",
                ReviewStatus::Changed => "Withdrawal unverified",
                ReviewStatus::Unavailable => "Unavailable",
            };
            (format!("{label} · {}", q.path), Choice::None)
        }));
        self.popup("Review interrupted clarification withdrawal", rows);
    }

    pub(super) fn session_deleted(&mut self, id: &str, questions: usize) {
        self.history = History::default();
        if self
            .session
            .as_ref()
            .is_some_and(|session| session.id == id)
        {
            self.session = None;
            self.usage = None;
            self.input.clear();
            self.attachments.clear();
            self.answer_form = None;
            self.reset_chat();
        } else if let Some(session) = &self.session {
            for item in session.history.iter().filter(|item| item["role"] == "user") {
                self.history.remember(&transcript::message_text(item));
            }
        }
        self.status = format!("Session deleted · {questions} question(s) withdrawn");
    }
    pub fn skills_menu(&mut self, catalog: Catalog) {
        let mut rows = catalog
            .skills
            .iter()
            .filter(|(n, _)| !catalog.errors.contains_key(*n))
            .map(|(n, s)| {
                (
                    format!("{} — {}", n, s.description),
                    Choice::Skill(n.clone()),
                )
            })
            .collect::<Vec<_>>();
        rows.extend(
            catalog
                .errors
                .iter()
                .map(|(n, e)| (format!("INVALID {n}: {e}"), Choice::None)),
        );
        if rows.is_empty() {
            rows.push(("No project Skills found".into(), Choice::None));
        }
        self.popup("Skills — Enter inserts an explicit invocation", rows);
    }
    fn action(&mut self, choice: Choice) -> Command {
        match choice {
            Choice::Edit
            | Choice::New(_)
            | Choice::Planning
            | Choice::Delivery
            | Choice::Inspect
            | Choice::Questions
            | Choice::Materials
            | Choice::Recovery
                if self.busy =>
            {
                self.status = "Wait for the active operation before editing project records".into()
            }
            Choice::Edit => {
                return self
                    .selected_path()
                    .map(Command::Edit)
                    .unwrap_or(Command::None);
            }
            Choice::New(kind) => return Command::New(kind.into()),
            Choice::Planning => return Command::Planning,
            Choice::Delivery => return Command::Delivery,
            Choice::Questions => return Command::Questions,
            Choice::Materials => return Command::Materials,
            Choice::Recovery => return Command::Recovery,
            Choice::Inspect => {
                if let Some(id) = self.visible().get(self.selected).and_then(|d| d.id.clone()) {
                    return Command::Inspect(crate::inspection::Request {
                        id,
                        target: crate::inspection::Target::Impact,
                    });
                }
                self.status = "Inspection needs a managed project record with an ID".into();
            }
            Choice::Category(n) => self.category(n),
            Choice::Collapse => {
                self.collapsed = !self.collapsed;
                if self.collapsed {
                    self.focus = Focus::Content;
                }
            }
            Choice::Maximize => {
                if self.maximized {
                    if let Some(scroll) = self.restore_scroll.take() {
                        self.scroll = scroll;
                    }
                } else {
                    self.restore_scroll = Some(self.scroll);
                }
                self.maximized = !self.maximized;
                self.focus = Focus::Content;
            }
            Choice::Open => {
                return self
                    .selected_path()
                    .map(Command::Open)
                    .unwrap_or(Command::None);
            }
            Choice::Properties => {
                let text = self
                    .visible()
                    .get(self.selected)
                    .map(|d| {
                        format!(
                            "{}\nType: {}\nSHA256: {}\n{}",
                            d.path,
                            d.kind,
                            d.hash,
                            serde_json::to_string_pretty(&d.metadata).unwrap_or_default()
                        )
                    })
                    .unwrap_or_default();
                self.popup(
                    "Properties / provenance",
                    text.lines()
                        .map(|l| (l.to_string(), Choice::None))
                        .collect(),
                );
            }
            Choice::Links => {
                let links = if self.mode == Mode::Chat {
                    &self.transcript.links[..]
                } else if self.focus == Focus::ProjectFile {
                    self.project_files.active_links()
                } else {
                    &self.document.links
                };
                let mut rows = links
                    .iter()
                    .enumerate()
                    .map(|(n, s)| (format!("[{}] {s}", n + 1), Choice::Link(s.clone())))
                    .collect::<Vec<_>>();
                if rows.is_empty() {
                    rows.push(("No links".into(), Choice::None));
                }
                self.popup("Links — Enter opens the selected target", rows);
            }
            Choice::Link(target) => {
                let source = if self.mode == Mode::Browse {
                    if self.focus == Focus::ProjectFile {
                        self.project_files.active_path().map(str::to_owned)
                    } else {
                        self.selected_path()
                    }
                } else {
                    None
                };
                return self.open_link(&target, source);
            }
            Choice::Reference => {
                if let Some(path) = self.selected_path() {
                    self.switch(Mode::Chat);
                    self.input
                        .insert(&format!("Please inspect [{path}]({path}). "));
                }
            }
            Choice::Latest => self.latest(),
            Choice::Skills => return Command::Skills,
            Choice::DecisionDraft(choice) => return Command::DecisionDraft(choice),
            Choice::ResumeSession(id) => return Command::ResumeSession(id),
            Choice::DeleteSession(review) => return Command::DeleteSession(review),
            Choice::ForceWithdrawSession(review) => return Command::ForceWithdrawSession(review),
            Choice::ForceWithdrawQuestion(review) => return Command::ForceWithdrawQuestion(review),
            Choice::OpenRoundAnswers => return Command::OpenRoundAnswers,
            Choice::ConfirmRoundRecovery(review, action) => {
                return Command::ConfirmRoundRecovery(review, action);
            }
            Choice::ConfirmProvider(choice) => {
                self.confirmed_transfer = Some(choice);
                self.notice("Destination confirmed. Repeat the intended action to continue.");
            }
            Choice::RestoreRewindSkills(skills) => {
                self.rewind_skills = skills;
                self.notice("Selected Skills will be used in the new conversation branch.");
            }
            Choice::Skill(name) => {
                self.switch(Mode::Chat);
                self.input.cursor = 0;
                self.input.insert(&format!("{}{name} ", '$'));
                self.focus = Focus::Composer;
            }
            Choice::None => {}
        }
        Command::None
    }
    fn open_link(&mut self, target: &str, source: Option<String>) -> Command {
        if target.starts_with("https://") || target.starts_with("http://") {
            return Command::Open(target.into());
        }
        Command::OpenProjectLink {
            target: target.into(),
            source,
        }
    }
    fn browse_link_at(&self, point: Position) -> Option<(Position, String, String)> {
        let area = self.regions.content;
        if !area.contains(point) {
            return None;
        }
        let target = self.document.link_at(
            self.scroll + usize::from(point.y - area.y),
            usize::from(point.x - area.x),
        )?;
        Some((point, self.selected_path()?, target.into()))
    }

    fn context_menu(&mut self) {
        if self.mode == Mode::Browse {
            self.popup(
                "Document actions",
                vec![
                    ("Edit project fields".into(), Choice::Edit),
                    ("Read document".into(), Choice::Maximize),
                    ("Open original".into(), Choice::Open),
                    ("Properties / provenance".into(), Choice::Properties),
                    ("F8 Impact / compare".into(), Choice::Inspect),
                    ("F9 Questions".into(), Choice::Questions),
                    ("F10 Materials".into(), Choice::Materials),
                    ("F11 Recovery".into(), Choice::Recovery),
                    ("Open link".into(), Choice::Links),
                    ("Reference in chat".into(), Choice::Reference),
                    ("Collapse / expand list".into(), Choice::Collapse),
                ],
            );
        } else {
            self.popup(
                "Conversation actions",
                vec![
                    ("Latest message and input".into(), Choice::Latest),
                    ("Open link".into(), Choice::Links),
                    ("Project Skills".into(), Choice::Skills),
                ],
            );
        }
    }
    fn scroll_by(&mut self, down: bool, n: usize) {
        if self.mode == Mode::Chat {
            self.dismiss_completion();
            let position = if self.follow {
                self.transcript_max_scroll()
            } else {
                self.transcript_scroll
            };
            self.scroll_chat_to(if down {
                position.saturating_add(n)
            } else {
                position.saturating_sub(n)
            });
        } else {
            let max = self
                .document
                .lines
                .len()
                .saturating_sub(self.regions.content.height as usize);
            self.scroll = if down {
                self.scroll.saturating_add(n).min(max)
            } else {
                self.scroll.saturating_sub(n)
            };
        }
    }
    fn bar_position(&mut self, y: u16) {
        let area = self.regions.bar;
        let max = if self.mode == Mode::Chat {
            self.transcript
                .lines
                .len()
                .saturating_sub(area.height as usize)
        } else {
            self.document
                .lines
                .len()
                .saturating_sub(area.height as usize)
        };
        let offset = max.saturating_mul(y.saturating_sub(area.y) as usize)
            / area.height.saturating_sub(1).max(1) as usize;
        if self.mode == Mode::Chat {
            self.scroll_chat_to(offset);
        } else {
            self.scroll = offset.min(max);
            self.focus = Focus::Content;
        }
    }
    pub fn event(&mut self, event: Event) -> Command {
        if matches!(&event, Event::FocusLost | Event::Resize(..))
            || matches!(&event, Event::Key(key) if key.kind == KeyEventKind::Press)
        {
            self.project_files.cancel_pointer();
        }
        if self.answer_form.as_ref().is_some_and(|form| form.visible) {
            return self.question_pane_event(event);
        }
        let before = (self.input.text.clone(), self.input.cursor);
        let was_skill = self.completion.as_ref().is_some_and(|p| p.skill);
        let command = self.handle_event(event);
        if before != (self.input.text.clone(), self.input.cursor) {
            self.refresh_completion();
            if command == Command::None
                && !was_skill
                && self.completion.as_ref().is_some_and(|p| p.skill)
            {
                return Command::RefreshSkills;
            }
        }
        command
    }
    fn question_pane_event(&mut self, event: Event) -> Command {
        use super::project_link::MouseAction;
        match event {
            Event::Mouse(mouse) => match self.project_files.mouse(mouse) {
                Some(MouseAction::OpenLink { source, target }) => {
                    return Command::OpenProjectLink {
                        target,
                        source: Some(source),
                    };
                }
                Some(MouseAction::Pane) => {
                    if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                        self.focus = if self.project_files.has_tabs() {
                            Focus::ProjectFile
                        } else {
                            Focus::Composer
                        };
                    }
                    return Command::None;
                }
                Some(MouseAction::Resize) => return Command::None,
                None if mouse.kind == MouseEventKind::Down(MouseButton::Left) => {
                    self.focus = Focus::Composer
                }
                None => {}
            },
            Event::Key(k)
                if k.code == KeyCode::F(3)
                    && k.kind == KeyEventKind::Press
                    && self.project_files.has_tabs() =>
            {
                if self.focus == Focus::ProjectFile {
                    self.focus_question();
                } else {
                    self.project_files.show();
                    self.focus = Focus::ProjectFile;
                }
                return Command::None;
            }
            Event::Key(k) if self.focus == Focus::ProjectFile => {
                if k.code == KeyCode::Tab && k.kind == KeyEventKind::Press {
                    self.focus_question();
                } else {
                    self.file_key(k);
                }
                return Command::None;
            }
            _ => {}
        }
        if self.focus == Focus::ProjectFile {
            return Command::None;
        }
        self.answer_form.as_mut().unwrap().event(event)
    }
    pub(super) fn focus_question(&mut self) {
        if self.answer_form.as_ref().is_some_and(|form| form.visible) {
            if self.project_files.full_width() {
                self.project_files.hide();
            }
            self.focus = Focus::Composer;
        }
    }
    fn foreground(&mut self) -> Foreground<'_> {
        match &mut self.form {
            Some(form) => Foreground::Form(form),
            None => Foreground::Panel(&mut self.panel),
        }
    }
    pub(super) fn show_project_file(&mut self, preview: super::project_link::Preview) {
        self.project_files.open(preview);
        self.dismiss_completion();
        self.focus = Focus::ProjectFile;
    }

    fn toggle_project_files(&mut self) {
        self.focus = if self.project_files.toggle() {
            self.dismiss_completion();
            Focus::ProjectFile
        } else {
            Focus::Composer
        };
    }

    fn file_key(&mut self, key: KeyEvent) -> bool {
        if !self.project_files.has_tabs() || key.kind == KeyEventKind::Release {
            return false;
        }
        let return_focus = if self.mode == Mode::Browse {
            Focus::Content
        } else {
            Focus::Composer
        };
        let press = key.kind == KeyEventKind::Press;
        match (key.code, key.modifiers) {
            (KeyCode::F(3), KeyModifiers::NONE) if press && self.mode == Mode::Chat => {
                self.toggle_project_files();
                return true;
            }
            _ if self.project_files.area.is_empty() => return false,
            (KeyCode::PageUp | KeyCode::PageDown, KeyModifiers::CONTROL) => {
                self.project_files.cycle(key.code == KeyCode::PageDown);
                return true;
            }
            _ if self.focus != Focus::ProjectFile => return false,
            (KeyCode::Esc, KeyModifiers::NONE) if press => {
                self.project_files.hide();
                self.focus = return_focus;
            }
            (KeyCode::Tab, KeyModifiers::NONE) if press => {
                if self.project_files.full_width() {
                    self.project_files.hide();
                }
                self.focus = if self.mode == Mode::Browse {
                    Focus::Documents
                } else {
                    return_focus
                };
            }
            (KeyCode::BackTab, _) if press && self.mode == Mode::Browse => {
                if self.project_files.full_width() {
                    self.project_files.hide();
                }
                self.focus = Focus::Content;
            }
            (KeyCode::Char('j' | 'k'), KeyModifiers::NONE) if self.mode == Mode::Browse => {
                self.project_files
                    .scroll_key(if key.code == KeyCode::Char('j') {
                        KeyCode::Down
                    } else {
                        KeyCode::Up
                    });
            }
            (KeyCode::Char(c), KeyModifiers::NONE)
                if self.mode == Mode::Browse && !matches!(c, 'l' | 'q') =>
            {
                return true;
            }
            (KeyCode::Delete, KeyModifiers::NONE) if press => {
                self.project_files.close_active();
                if !self.project_files.has_tabs() {
                    self.focus = return_focus;
                }
            }
            (KeyCode::Left | KeyCode::Right, KeyModifiers::NONE) => {
                self.project_files.cycle(key.code == KeyCode::Right);
            }
            (code, KeyModifiers::NONE) => return self.project_files.scroll_key(code),
            _ => return false,
        }
        true
    }

    fn handle_event(&mut self, event: Event) -> Command {
        match self.foreground() {
            Foreground::Panel(Panel::Workspace) => self.workspace_event(event),
            Foreground::Form(form) => match form.event(event) {
                super::form::Action::None => Command::None,
                super::form::Action::Review => Command::ReviewEdit,
                super::form::Action::Save => Command::SaveEdit,
                super::form::Action::Close => Command::CloseEdit,
            },
            Foreground::Panel(Panel::Recovery(panel)) => panel.event(event),
            Foreground::Panel(Panel::Inspector(panel)) => panel.event(event),
            Foreground::Panel(Panel::Materials(panel)) => panel.event(event),
            Foreground::Panel(Panel::Questions(panel)) => panel.event(event),
            Foreground::Panel(Panel::Delivery(panel)) => panel.event(event),
            Foreground::Panel(Panel::Planner(panel)) => panel.event(event),
        }
    }
    fn workspace_event(&mut self, event: Event) -> Command {
        if self.mode == Mode::Chat
            && self.menu.is_none()
            && let Event::Key(key) = &event
            && let Some(prompt) = &mut self.approval
            && prompt.owns_key(*key)
        {
            if key.kind != KeyEventKind::Press {
                return Command::None;
            }
            self.selection = None;
            self.selected_block = None;
            self.transcript_click = None;
            let decision = prompt.key(*key);
            return decision.map_or(Command::None, |decision| self.approval_command(decision));
        }
        match &event {
            Event::Mouse(mouse)
                if self.composer_drag.is_some()
                    && matches!(
                        mouse.kind,
                        MouseEventKind::Drag(MouseButton::Left)
                            | MouseEventKind::Up(MouseButton::Left)
                    ) =>
            {
                return self.select_composer(*mouse);
            }
            Event::Mouse(mouse) if matches!(mouse.kind, MouseEventKind::Down(_)) => {
                self.composer_drag = None;
                self.composer_selection = None;
                if !self
                    .composer_inner()
                    .contains((mouse.column, mouse.row).into())
                {
                    self.composer_click = None;
                }
            }
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                let copy = self.mode == Mode::Chat
                    && self.focus == Focus::Composer
                    && self.menu.is_none()
                    && self.approval.is_none()
                    && key.code == KeyCode::Char('c')
                    && key.modifiers.contains(KeyModifiers::CONTROL);
                if copy
                    && let Some(range) = &self.composer_selection
                    && let Some(text) = self.input.text.get(range.clone())
                {
                    return Command::CopyText(text.into());
                }
                self.clear_composer_selection();
            }
            Event::Key(key)
                if key.kind == KeyEventKind::Repeat
                    && matches!(key.code, KeyCode::Left | KeyCode::Right)
                    && self.mode == Mode::Chat
                    && self.focus == Focus::Composer
                    && self.menu.is_none()
                    && self.approval.is_none()
                    && self.rewind.is_none() =>
            {
                self.clear_composer_selection();
                self.input.key(*key);
                return Command::None;
            }
            Event::Resize(..) | Event::FocusLost | Event::Paste(_) => {
                self.clear_composer_selection()
            }
            _ => {}
        }
        if self.mode == Mode::Chat
            && !self.busy
            && self.rewind_draft.is_none()
            && self.approval.is_none()
            && self.menu.is_none()
            && self.rewind.is_none()
            && matches!(&event, Event::Key(k) if k.kind == KeyEventKind::Press && k.code == KeyCode::F(12))
        {
            return Command::OpenRound;
        }
        if self.rewind.is_some() {
            return match event {
                Event::Key(key) if key.kind == KeyEventKind::Press && key.modifiers.is_empty() => {
                    self.rewind_key(key)
                }
                _ => Command::None,
            };
        }
        if !matches!(&event, Event::Key(key) if key.code == KeyCode::Esc && key.modifiers.is_empty())
        {
            self.rewind_esc = None;
        }
        if !matches!(
            &event,
            Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left)
                    | MouseEventKind::Up(MouseButton::Left)
                    | MouseEventKind::Moved,
                ..
            })
        ) {
            self.transcript_click = None;
        }
        if matches!(
            &event,
            Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(_),
                ..
            }) | Event::Key(_)
                | Event::Resize(..)
                | Event::FocusLost
        ) {
            self.selected_block = None;
        }
        if self.selection.is_some() {
            match &event {
                Event::Mouse(mouse) => match mouse.kind {
                    MouseEventKind::Drag(MouseButton::Left)
                    | MouseEventKind::Up(MouseButton::Left) => {
                        return self.select_transcript(*mouse);
                    }
                    MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => return Command::None,
                    MouseEventKind::Down(_) => self.selection = None,
                    _ => {}
                },
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    self.selection = None;
                    if key.code == KeyCode::Esc {
                        return Command::None;
                    }
                }
                Event::Resize(..) | Event::FocusLost | Event::Paste(_) => self.selection = None,
                _ => {}
            }
        }
        if self.mode == Mode::Browse && self.menu.is_none() {
            match &event {
                Event::Mouse(m) if m.kind == MouseEventKind::Down(MouseButton::Left) => {
                    self.browse_link_press = self.browse_link_at((m.column, m.row).into());
                }
                Event::Mouse(m) if m.kind == MouseEventKind::Up(MouseButton::Left) => {
                    if let Some(link) = self.browse_link_press.take()
                        && self.browse_link_at((m.column, m.row).into()).as_ref() == Some(&link)
                    {
                        return self.open_link(&link.2, Some(link.1));
                    }
                }
                Event::Mouse(m) if m.kind == MouseEventKind::Moved => {}
                _ => self.browse_link_press = None,
            }
        }
        if self.menu.is_none() {
            match &event {
                Event::Key(key) if self.file_key(*key) => return Command::None,
                Event::Mouse(mouse)
                    if mouse.kind == MouseEventKind::Down(MouseButton::Left)
                        && self
                            .regions
                            .files_toggle
                            .contains((mouse.column, mouse.row).into()) =>
                {
                    self.toggle_project_files();
                    return Command::None;
                }
                Event::Mouse(mouse) if !self.dragging => {
                    use super::project_link::MouseAction;
                    match self.project_files.mouse(*mouse) {
                        Some(MouseAction::Resize) => return Command::None,
                        Some(MouseAction::OpenLink { source, target }) => {
                            return self.open_link(&target, Some(source));
                        }
                        Some(MouseAction::Pane) => {
                            if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                                self.dismiss_completion();
                                self.focus = if self.project_files.has_tabs() {
                                    Focus::ProjectFile
                                } else if self.mode == Mode::Browse {
                                    Focus::Content
                                } else {
                                    Focus::Composer
                                };
                            }
                            return Command::None;
                        }
                        None => {}
                    }
                }
                _ => {}
            }
        }
        if self.mode == Mode::Chat
            && self.menu.is_none()
            && let Some(prompt) = &mut self.approval
        {
            match &event {
                Event::Paste(_) => return Command::None,
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    let passthrough = matches!(
                        key.code,
                        KeyCode::PageUp | KeyCode::PageDown | KeyCode::F(2)
                    ) || key.code == KeyCode::Char('t')
                        && key.modifiers.contains(KeyModifiers::CONTROL);
                    if !passthrough {
                        return Command::None;
                    }
                }
                Event::Mouse(mouse) if prompt.area.contains((mouse.column, mouse.row).into()) => {
                    let decision = prompt.mouse(*mouse);
                    return decision
                        .map(|d| self.approval_command(d))
                        .unwrap_or(Command::None);
                }
                Event::Mouse(mouse) => {
                    let p = (mouse.column, mouse.row).into();
                    if !(self.regions.transcript.contains(p)
                        || self.regions.bar.contains(p)
                        || self.regions.back_to_bottom.contains(p)
                        || self.regions.browse.contains(p)
                        || self.regions.chat.contains(p))
                    {
                        return Command::None;
                    }
                }
                _ => {}
            }
        }
        match event {
            Event::Paste(text)
                if self.mode == Mode::Chat
                    && self.focus == Focus::Composer
                    && self.menu.is_none() =>
            {
                self.input.insert(&text);
                self.history.edited();
            }
            Event::Key(key) if key.kind == KeyEventKind::Press => return self.key(key),
            Event::Mouse(mouse) => {
                let p = Position::new(mouse.column, mouse.row);
                if mouse.kind == MouseEventKind::Down(MouseButton::Left)
                    && !self.regions.transcript.contains(p)
                {
                    self.transcript_click = None;
                }
                if let Some(menu) = &mut self.menu {
                    match mouse.kind {
                        MouseEventKind::ScrollUp => menu.selected = menu.selected.saturating_sub(1),
                        MouseEventKind::ScrollDown => {
                            menu.selected =
                                (menu.selected + 1).min(menu.rows.len().saturating_sub(1))
                        }
                        MouseEventKind::Down(MouseButton::Left)
                            if menu.delete_button.contains(p) =>
                        {
                            if let Some(id) = menu.session_to_delete(menu.selected) {
                                self.menu = None;
                                return Command::ReviewSessionDeletion(id);
                            }
                        }
                        MouseEventKind::Down(button)
                            if button == MouseButton::Right
                                || (button == MouseButton::Left
                                    && mouse.modifiers.contains(KeyModifiers::CONTROL)
                                    && menu.is_session_picker()) =>
                        {
                            if let Some(id) =
                                menu.row_at(p).and_then(|row| menu.session_to_delete(row))
                            {
                                self.menu = None;
                                return Command::ReviewSessionDeletion(id);
                            }
                        }
                        MouseEventKind::Down(MouseButton::Left) => {
                            if let Some(n) = menu.row_at(p) {
                                if let Some((_, choice)) = menu.rows.get(n).cloned() {
                                    self.menu = None;
                                    return self.action(choice);
                                }
                            } else {
                                self.menu = None;
                            }
                        }
                        _ => {}
                    }
                    return Command::None;
                }
                if let Some(popup) = &mut self.completion {
                    if popup.area.contains(p) {
                        match mouse.kind {
                            MouseEventKind::ScrollUp => popup.move_by(false),
                            MouseEventKind::ScrollDown => popup.move_by(true),
                            MouseEventKind::Down(MouseButton::Left) => {
                                let n = popup.offset
                                    + mouse.row.saturating_sub(popup.area.y + 1) as usize;
                                if mouse.row > popup.area.y
                                    && mouse.row < popup.area.bottom().saturating_sub(1)
                                    && n < popup.items.len()
                                {
                                    popup.selected = n;
                                    self.accept_completion();
                                }
                            }
                            _ => {}
                        }
                        return Command::None;
                    }
                    if matches!(mouse.kind, MouseEventKind::Down(_)) {
                        self.dismiss_completion();
                    }
                }
                if self.mode == Mode::Chat
                    && (self.regions.transcript.contains(p)
                        || self.regions.bar.contains(p)
                        || self.regions.back_to_bottom.contains(p))
                {
                    self.focus = Focus::Composer;
                }
                match mouse.kind {
                    MouseEventKind::Down(MouseButton::Left)
                        if self.regions.back_to_bottom.contains(p) =>
                    {
                        self.latest()
                    }
                    MouseEventKind::Down(MouseButton::Left)
                        if self
                            .regions
                            .image_buttons
                            .iter()
                            .any(|(r, _)| r.contains(p)) =>
                    {
                        if let Some((_, index)) = self
                            .regions
                            .image_buttons
                            .iter()
                            .find(|(r, _)| r.contains(p))
                            && *index < self.attachments.len()
                        {
                            self.attachments.remove(*index);
                        }
                    }
                    MouseEventKind::Up(_) => self.dragging = false,
                    MouseEventKind::Drag(MouseButton::Left) if self.dragging => {
                        self.bar_position(mouse.row)
                    }
                    MouseEventKind::Down(MouseButton::Left) if self.regions.bar.contains(p) => {
                        self.dragging = true;
                        self.bar_position(mouse.row);
                    }
                    MouseEventKind::Down(MouseButton::Left) if self.regions.browse.contains(p) => {
                        self.switch(Mode::Browse)
                    }
                    MouseEventKind::Down(MouseButton::Left) if self.regions.chat.contains(p) => {
                        self.switch(Mode::Chat)
                    }
                    MouseEventKind::Down(MouseButton::Left)
                        if self.regions.recovery.contains(p) =>
                    {
                        return self.action(Choice::Recovery);
                    }
                    MouseEventKind::Down(MouseButton::Left)
                        if self.regions.delivery.contains(p) =>
                    {
                        return self.action(Choice::Delivery);
                    }
                    MouseEventKind::Down(MouseButton::Left)
                        if self.regions.planning.contains(p) =>
                    {
                        return self.action(Choice::Planning);
                    }
                    MouseEventKind::Down(MouseButton::Left) if self.regions.status.contains(p) => {
                        let text = self.status_details();
                        self.popup(
                            "Session status",
                            text.lines()
                                .map(|l| (l.to_string(), Choice::None))
                                .collect(),
                        );
                    }
                    MouseEventKind::Down(MouseButton::Left) if self.regions.more.contains(p) => {
                        self.categories()
                    }
                    MouseEventKind::Down(MouseButton::Left)
                        if self.regions.collapse.contains(p) =>
                    {
                        return self.action(Choice::Collapse);
                    }
                    MouseEventKind::Down(MouseButton::Left)
                        if self.regions.maximize.contains(p) =>
                    {
                        return self.action(Choice::Maximize);
                    }
                    MouseEventKind::Down(button) => {
                        if let Some((_, n)) =
                            self.regions.categories.iter().find(|(r, _)| r.contains(p))
                        {
                            self.category(*n);
                        } else if self.regions.list.contains(p) {
                            self.focus = Focus::Documents;
                            if mouse.row > self.regions.list.y {
                                self.select(
                                    self.list_state.offset()
                                        + mouse.row.saturating_sub(self.regions.list.y + 1)
                                            as usize,
                                );
                            }
                        } else if self.regions.content.contains(p) {
                            self.focus = Focus::Content;
                        } else if self.regions.transcript.contains(p) {
                            self.focus = Focus::Composer;
                            if button == MouseButton::Left {
                                self.selection = Some(Selection::new(self.regions.transcript, p));
                            }
                        } else if button == MouseButton::Left && self.composer_inner().contains(p) {
                            self.focus = Focus::Composer;
                            let cell = self.composer_cell(p);
                            self.input.cursor = cell.caret;
                            self.composer_drag = Some(ComposerDrag {
                                cell,
                                point: p,
                                moved: false,
                            });
                        }
                        if button == MouseButton::Right
                            && !(self.mode == Mode::Chat
                                && (self.regions.transcript.contains(p)
                                    || self.regions.bar.contains(p)
                                    || self.regions.back_to_bottom.contains(p)))
                        {
                            self.context_menu();
                        }
                    }
                    MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                        let down = mouse.kind == MouseEventKind::ScrollDown;
                        if self.mode == Mode::Browse && self.regions.list.contains(p) {
                            self.focus = Focus::Documents;
                            self.select(if down {
                                self.selected + 3
                            } else {
                                self.selected.saturating_sub(3)
                            });
                        } else if self.regions.transcript.contains(p)
                            || self.regions.back_to_bottom.contains(p)
                            || self.regions.content.contains(p)
                            || self.regions.bar.contains(p)
                        {
                            self.scroll_by(down, 3);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        Command::None
    }
    fn clear_composer_selection(&mut self) {
        self.composer_drag = None;
        self.composer_selection = None;
        self.composer_click = None;
    }

    fn composer_inner(&self) -> Rect {
        self.regions.composer.inner(Margin::new(1, 1))
    }

    fn composer_cell(&self, point: Position) -> Cell {
        let area = self.composer_inner();
        let (row, column) = if point.y < area.y {
            (self.editor_offset.saturating_sub(1), 0)
        } else if point.y >= area.bottom() {
            (
                self.editor_offset + area.height as usize,
                area.width as usize,
            )
        } else {
            (
                self.editor_offset + (point.y - area.y) as usize,
                point.x.saturating_sub(area.x) as usize,
            )
        };
        self.input.cell(area.width as usize, row, column)
    }

    fn select_composer(&mut self, mouse: MouseEvent) -> Command {
        let Some(mut drag) = self.composer_drag.take() else {
            return Command::None;
        };
        let point = Position::new(mouse.column, mouse.row);
        let dragging = mouse.kind == MouseEventKind::Drag(MouseButton::Left);
        if dragging || drag.point != point {
            self.composer_click = None;
            let end = self.composer_cell(point).caret;
            let start = drag.cell.caret;
            self.input.cursor = end;
            self.composer_selection = (start != end).then(|| start.min(end)..start.max(end));
            drag.moved = true;
            drag.point = point;
        }
        if dragging {
            self.composer_drag = Some(drag);
            return Command::None;
        }
        let glyph = drag.cell.glyph;
        if !drag.moved && !glyph.is_empty() {
            let now = Instant::now();
            if self.composer_click.take().is_some_and(|(first, cell)| {
                now.duration_since(first) <= Duration::from_millis(400) && glyph == cell
            }) {
                self.composer_selection = self.input.unit_at(glyph.start).or(Some(glyph));
            } else {
                self.composer_click = Some((now, glyph));
            }
        }
        self.composer_selection
            .as_ref()
            .and_then(|range| self.input.text.get(range.clone()))
            .map_or(Command::None, |text| Command::CopyText(text.into()))
    }

    fn select_transcript(&mut self, mouse: MouseEvent) -> Command {
        let Some(mut selection) = self.selection.take() else {
            return Command::None;
        };
        selection.update(Position::new(mouse.column, mouse.row));
        if mouse.kind == MouseEventKind::Drag(MouseButton::Left) {
            self.selection = Some(selection);
            return Command::None;
        }
        if let Some(row) = selection.clicked_row() {
            let row = self.transcript_scroll + row;
            if let Some((_, id)) = self.chat_headers.iter().find(|(r, _)| *r == row) {
                self.transcript_click = None;
                self.messages.toggle(*id);
            } else {
                let column = (mouse.column - self.regions.transcript.x) as usize;
                if let Some(target) = self.transcript.link_at(row, column).map(str::to_owned) {
                    self.transcript_click = None;
                    return self.open_link(&target, None);
                }
                return self.click_transcript_block(row, Position::new(mouse.column, mouse.row));
            }
            Command::None
        } else {
            selection
                .text(&self.transcript, self.transcript_scroll)
                .map_or(Command::None, Command::CopyText)
        }
    }
    fn click_transcript_block(&mut self, row: usize, point: Position) -> Command {
        let previous = self.transcript_click.take();
        let width = self.regions.transcript.width as usize;
        let column = (point.x - self.regions.transcript.x) as usize;
        let Some(block) = BlockSelection::at(&self.transcript, row, column, width) else {
            return Command::None;
        };
        let click = TranscriptClick {
            at: Instant::now(),
            point,
            row,
            text: self.transcript.lines[row].to_string(),
        };
        if previous.is_some_and(|last| {
            click.at.duration_since(last.at) <= Duration::from_millis(400)
                && last.point.y == click.point.y
                && last.point.x.abs_diff(click.point.x) <= 1
                && last.row == click.row
                && last.text == click.text
        }) {
            let text = block.text(&self.transcript);
            self.selected_block = Some(block);
            Command::CopyText(text)
        } else {
            self.transcript_click = Some(click);
            Command::None
        }
    }
    fn categories(&mut self) {
        self.popup(
            "Document categories",
            TABS.iter()
                .enumerate()
                .map(|(n, (icon, name))| {
                    (
                        if self.icons {
                            format!("{icon} {name}")
                        } else {
                            name.to_string()
                        },
                        Choice::Category(n),
                    )
                })
                .collect(),
        );
    }
    fn key(&mut self, key: KeyEvent) -> Command {
        if key.code == KeyCode::Char('c')
            && key.modifiers.contains(KeyModifiers::CONTROL)
            && self.mode == Mode::Chat
            && self.menu.is_none()
            && self.focus != Focus::ProjectFile
        {
            self.input.clear();
            self.attachments.clear();
            self.rewind_draft = None;
            self.rewind_skills.clear();
            self.confirmed_transfer = None;
            self.discard_draft_read();
            self.history.edited();
            self.dismiss_completion();
            return Command::None;
        }
        // A key is consumed by one layer only. Repeat events never cascade Esc into cancellation.
        if let Some(menu) = &mut self.menu {
            match key.code {
                KeyCode::Esc => self.menu = None,
                KeyCode::Up => menu.selected = menu.selected.saturating_sub(1),
                KeyCode::Down => {
                    menu.selected = (menu.selected + 1).min(menu.rows.len().saturating_sub(1))
                }
                KeyCode::Delete | KeyCode::Backspace => {
                    if let Some(id) = menu.session_to_delete(menu.selected) {
                        self.menu = None;
                        return Command::ReviewSessionDeletion(id);
                    }
                }
                KeyCode::Enter => {
                    let choice = menu
                        .rows
                        .get(menu.selected)
                        .map(|(_, c)| c.clone())
                        .unwrap_or(Choice::None);
                    self.menu = None;
                    return self.action(choice);
                }
                _ => {}
            }
            return Command::None;
        }
        if self.mode == Mode::Chat {
            if key.code == KeyCode::Esc
                && key.modifiers.is_empty()
                && !self.busy
                && self.rewind_draft.take().is_some()
            {
                self.input.clear();
                self.attachments.clear();
                self.rewind_skills.clear();
                self.confirmed_transfer = None;
                self.discard_draft_read();
                self.history.edited();
                return Command::None;
            }
            if key.code == KeyCode::Esc
                && key.modifiers.is_empty()
                && !self.busy
                && self.focus == Focus::Composer
                && self.input.text.is_empty()
                && self.attachments.is_empty()
                && !self.draft_read_pending
                && self.rewind_draft.is_none()
                && self.session.as_ref().is_some_and(Session::can_rewind)
            {
                let now = Instant::now();
                if self.rewind_esc.is_some_and(|(first, _)| {
                    now.duration_since(first) <= Duration::from_millis(500)
                }) {
                    if let Err(error) = self.open_rewind() {
                        self.rewind_esc = None;
                        self.status = error.to_string();
                    }
                    return Command::None;
                }
                self.rewind_esc = Some((now, (self.transcript_scroll, self.follow)));
            }
            if key.code == KeyCode::Esc && !self.follow {
                self.dismiss_completion();
                self.latest();
                return Command::None;
            }
            if self.focus == Focus::Composer && key.modifiers.contains(KeyModifiers::CONTROL) {
                if key.code == KeyCode::Char('v') {
                    if !self.draft_read_pending {
                        self.dismiss_completion();
                        return Command::PasteClipboard;
                    }
                    return Command::None;
                }
                if key.code == KeyCode::Char('x') {
                    self.attachments.pop();
                    return Command::None;
                }
            }
            if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('t') {
                self.messages.toggle_all();
                return Command::None;
            }
            if key.modifiers.contains(KeyModifiers::CONTROL)
                && key.code == KeyCode::Char('d')
                && self.focus == Focus::Composer
                && self.input.text.is_empty()
                && self.attachments.is_empty()
                && !self.draft_read_pending
            {
                return Command::Quit;
            }
            if self.focus == Focus::Composer && self.completion.is_some() {
                match key.code {
                    KeyCode::Esc => {
                        self.dismiss_completion();
                        return Command::None;
                    }
                    KeyCode::Up => {
                        self.completion.as_mut().unwrap().move_by(false);
                        return Command::None;
                    }
                    KeyCode::Down => {
                        self.completion.as_mut().unwrap().move_by(true);
                        return Command::None;
                    }
                    KeyCode::Tab | KeyCode::Enter if key.modifiers.is_empty() => {
                        // Exact exit commands remain a single Enter even with suggestions open.
                        if key.code == KeyCode::Enter
                            && matches!(self.input.text.trim(), "/exit" | "/quit")
                        {
                            return Command::Quit;
                        }
                        if key.code != KeyCode::Enter
                            || !matches!(
                                self.input.text.trim_end(),
                                "/session"
                                    | "/sessions"
                                    | "/resume"
                                    | "/decision-draft"
                                    | "/rewind"
                                    | "/recover-questions"
                                    | "/cancel-answer"
                                    | "/confirm-answer"
                            )
                        {
                            self.accept_completion();
                            return Command::None;
                        }
                    }
                    _ => {}
                }
            }
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('q') {
            return if self.busy {
                self.status = "Cancel the active operation before exiting".into();
                Command::None
            } else {
                Command::Quit
            };
        }
        match key.code {
            KeyCode::F(1) => {
                self.popup(
                    "Help",
                    help()
                        .lines()
                        .map(|l| (l.to_string(), Choice::None))
                        .collect(),
                );
                return Command::None;
            }
            KeyCode::F(2) => {
                self.switch(if self.mode == Mode::Browse {
                    Mode::Chat
                } else {
                    Mode::Browse
                });
                return Command::None;
            }
            _ => {}
        }
        if self.mode == Mode::Browse {
            if key.modifiers.contains(KeyModifiers::ALT) {
                match key.code {
                    KeyCode::Char('0') => self.categories(),
                    KeyCode::Char(c) if ('1'..='9').contains(&c) => {
                        self.category((c as u8 - b'1') as usize)
                    }
                    KeyCode::Left => self.category((self.tab + TABS.len() - 1) % TABS.len()),
                    KeyCode::Right => self.category((self.tab + 1) % TABS.len()),
                    _ => {}
                }
                return Command::None;
            }
            match key.code {
                KeyCode::F(5) => return self.action(Choice::Planning),
                KeyCode::F(7) => return self.action(Choice::Delivery),
                KeyCode::F(8) => return self.action(Choice::Inspect),
                KeyCode::F(9) => return self.action(Choice::Questions),
                KeyCode::F(10) => return self.action(Choice::Materials),
                KeyCode::F(11) => return self.action(Choice::Recovery),
                KeyCode::F(3) => return self.action(Choice::Collapse),
                KeyCode::F(4) => return self.action(Choice::Maximize),
                KeyCode::F(6) => self.icons = !self.icons,
                KeyCode::Esc => {
                    if self.maximized
                        && let Some(scroll) = self.restore_scroll.take()
                    {
                        self.scroll = scroll;
                    }
                    self.maximized = false;
                    self.collapsed = false;
                    self.focus = Focus::Documents;
                }
                KeyCode::Enter => self.focus = Focus::Content,
                KeyCode::Tab | KeyCode::BackTab => {
                    self.focus =
                        if self.focus == Focus::Content && !self.project_files.area.is_empty() {
                            Focus::ProjectFile
                        } else if self.focus == Focus::Documents {
                            Focus::Content
                        } else {
                            self.collapsed = false;
                            self.maximized = false;
                            Focus::Documents
                        };
                }
                KeyCode::Up | KeyCode::Char('k') if self.focus == Focus::Documents => {
                    self.select(self.selected.saturating_sub(1))
                }
                KeyCode::Down | KeyCode::Char('j') if self.focus == Focus::Documents => {
                    self.select(self.selected + 1)
                }
                KeyCode::Up | KeyCode::Char('k') => self.scroll_by(false, 1),
                KeyCode::Down | KeyCode::Char('j') => self.scroll_by(true, 1),
                KeyCode::PageUp => self.scroll_by(false, self.regions.content.height as usize),
                KeyCode::PageDown => self.scroll_by(true, self.regions.content.height as usize),
                KeyCode::Home => self.scroll = 0,
                KeyCode::End => self.scroll = usize::MAX,
                KeyCode::Char('r') => return Command::Refresh,
                KeyCode::Char('e') => return self.action(Choice::Edit),
                KeyCode::Char('n') if !self.busy => self.popup(
                    "New project record",
                    vec![
                        ("PBI".into(), Choice::New("pbi")),
                        ("Risk".into(), Choice::New("risk")),
                        ("Decision".into(), Choice::New("decision")),
                    ],
                ),
                KeyCode::Char('o') => return self.action(Choice::Open),
                KeyCode::Char('p') => return self.action(Choice::Properties),
                KeyCode::Char('l') => return self.action(Choice::Links),
                KeyCode::Char('q') if !self.busy => return Command::Quit,
                _ => {}
            }
        } else {
            match key.code {
                KeyCode::Up
                    if self.focus == Focus::Composer
                        && !self.input.text[..self.input.cursor].contains('\n') =>
                {
                    self.history.recall(&mut self.input, false)
                }
                KeyCode::Down
                    if self.focus == Focus::Composer
                        && !self.input.text[self.input.cursor..].contains('\n') =>
                {
                    self.history.recall(&mut self.input, true)
                }
                KeyCode::Esc if self.focus == Focus::Transcript || !self.follow => self.latest(),
                KeyCode::Esc if self.busy => return Command::Cancel,
                KeyCode::Esc => {}
                KeyCode::PageUp => self.scroll_by(false, self.regions.transcript.height as usize),
                KeyCode::PageDown => self.scroll_by(true, self.regions.transcript.height as usize),
                KeyCode::Tab if self.focus == Focus::Transcript => self.focus = Focus::Composer,
                KeyCode::BackTab => {
                    self.dismiss_completion();
                    self.focus = Focus::Transcript;
                }
                KeyCode::Home if self.focus == Focus::Transcript => {
                    self.scroll_chat_to(0);
                }
                KeyCode::End if self.focus == Focus::Transcript => self.latest(),
                KeyCode::Up if self.focus == Focus::Transcript => self.scroll_by(false, 1),
                KeyCode::Down if self.focus == Focus::Transcript => self.scroll_by(true, 1),
                KeyCode::Enter
                    if self.focus == Focus::Composer
                        && !key
                            .modifiers
                            .intersects(KeyModifiers::ALT | KeyModifiers::SHIFT) =>
                {
                    if matches!(self.input.text.trim(), "/exit" | "/quit") {
                        return Command::Quit;
                    }
                    if self.draft_read_pending {
                        self.status = "Waiting for input; Ctrl+C discards the draft".into();
                    } else if self.busy {
                        if let Some(turn) = &self.active_turn {
                            if self
                                .input
                                .text
                                .strip_prefix("/steer")
                                .is_some_and(|tail| tail.starts_with(char::is_whitespace))
                            {
                                self.follow = true;
                                self.history.remember(&self.input.text);
                                return Command::Steer {
                                    turn_id: turn.id().into(),
                                    input: self.input.take(),
                                };
                            }
                            self.status =
                                "Running · /steer TEXT corrects the turn · Esc cancels".into();
                        } else {
                            self.status = "Running · draft retained · Esc cancels".into();
                        }
                    } else if !self.input.text.trim().is_empty() || !self.attachments.is_empty() {
                        self.latest();
                        if self.rewind_draft.is_none()
                            && let Some(path) = self.input.text.strip_prefix("/attach")
                            && (path.is_empty() || path.starts_with(char::is_whitespace))
                        {
                            let path = path.trim();
                            if path.is_empty() {
                                self.status = "Use /attach PATH to load a local PNG or JPEG".into();
                                return Command::None;
                            }
                            let path = path.to_owned();
                            self.history.remember(&self.input.text);
                            self.input.clear();
                            return Command::AttachImage(path);
                        }
                        self.history.remember(&self.input.text);
                        return Command::Submit(self.input.take());
                    }
                }
                _ if self.focus == Focus::Composer => {
                    let before = self.input.text.clone();
                    self.input.key(key);
                    if before != self.input.text {
                        self.history.edited();
                    }
                }
                _ => {}
            }
        }
        Command::None
    }
    pub fn draw(&mut self, f: &mut ratatui::Frame) {
        if let Some(form) = self.answer_form.as_mut().filter(|f| f.visible) {
            let (left, right) = self.project_files.layout(f.area(), true);
            if left.is_empty() {
                self.focus = Focus::ProjectFile;
            }
            if right.is_empty() {
                self.focus = Focus::Composer;
            }
            if !left.is_empty() {
                form.draw(f, left, self.focus != Focus::ProjectFile);
            }
            if !right.is_empty() {
                self.project_files.draw(f, self.focus == Focus::ProjectFile);
            }
            return;
        }
        match self.foreground() {
            Foreground::Panel(Panel::Workspace) => self.draw_content(f),
            Foreground::Form(panel) => return panel.draw(f),
            Foreground::Panel(Panel::Recovery(panel)) => return panel.draw(f),
            Foreground::Panel(Panel::Inspector(panel)) => panel.draw(f),
            Foreground::Panel(Panel::Materials(panel)) => return panel.draw(f),
            Foreground::Panel(Panel::Questions(panel)) => return panel.draw(f),
            Foreground::Panel(Panel::Delivery(panel)) => panel.draw(f),
            Foreground::Panel(Panel::Planner(panel)) => panel.draw(f),
        }
        if let Some(error) = &self.refresh_error {
            let area = f.area();
            let row = Rect::new(area.x, area.y, area.width, area.height.min(1));
            f.render_widget(
                Paragraph::new(format!(
                    "Files unavailable — {error} — retrying automatically"
                ))
                .style(Style::default().fg(Color::Black).bg(Color::Yellow)),
                row,
            );
        }
    }
    fn draw_content(&mut self, f: &mut ratatui::Frame) {
        let all = f.area();
        self.regions = Regions::default();
        let outer = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Min(0),
                Constraint::Length(1),
            ])
            .split(all);
        self.regions.browse = Rect::new(
            outer[0].x,
            outer[0].y,
            outer[0].width.min(18),
            outer[0].height,
        );
        self.regions.chat = Rect::new(
            outer[0].x + outer[0].width.min(18),
            outer[0].y,
            outer[0].width.saturating_sub(18).min(18),
            outer[0].height,
        );
        for (area, label, active) in [
            (self.regions.browse, " Browse ", self.mode == Mode::Browse),
            (self.regions.chat, " Agent Chat ", self.mode == Mode::Chat),
        ] {
            f.render_widget(
                Paragraph::new(label).style(if active {
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::Gray)
                }),
                area,
            );
        }
        if self.mode == Mode::Browse {
            self.regions.planning = Rect::new(
                outer[0].x + outer[0].width.min(36),
                outer[0].y,
                outer[0].width.saturating_sub(36).min(20),
                outer[0].height,
            );
            f.render_widget(
                Paragraph::new(" F5 Planning ").style(Style::default().fg(Color::Gray)),
                self.regions.planning,
            );
            self.regions.delivery = Rect::new(
                outer[0].x + outer[0].width.min(56),
                outer[0].y,
                outer[0].width.saturating_sub(56).min(20),
                outer[0].height,
            );
            f.render_widget(
                Paragraph::new(" F7 Delivery ").style(Style::default().fg(Color::Gray)),
                self.regions.delivery,
            );
            let (browser, files) = self.project_files.layout(outer[1], true);
            if !browser.is_empty() {
                self.draw_browser(f, browser);
            } else {
                self.focus = Focus::ProjectFile;
            }
            if !files.is_empty() {
                self.project_files.draw(f, self.focus == Focus::ProjectFile);
            }
            self.regions.recovery = Rect::new(
                outer[0].x + outer[0].width.min(76),
                outer[0].y,
                outer[0].width.saturating_sub(76).min(20),
                outer[0].height,
            );
            f.render_widget(
                Paragraph::new(" F11 Recovery ").style(Style::default().fg(Color::Gray)),
                self.regions.recovery,
            );
        } else {
            let (chat, files) = self.project_files.layout(outer[1], false);
            if files.is_empty() && self.focus == Focus::ProjectFile {
                self.focus = Focus::Composer;
            }
            if !chat.is_empty() {
                self.draw_chat(f, chat);
            }
            if !files.is_empty() {
                self.project_files.draw(f, self.focus == Focus::ProjectFile);
            }
            if self.project_files.has_tabs() {
                self.regions.files_toggle = Rect::new(
                    self.regions.chat.right(),
                    outer[0].y,
                    outer[0]
                        .right()
                        .saturating_sub(self.regions.chat.right())
                        .min(21),
                    outer[0].height,
                );
                f.render_widget(
                    Paragraph::new(self.project_files.toggle_label())
                        .style(Style::default().fg(Color::Cyan)),
                    self.regions.files_toggle,
                );
            }
        }
        self.regions.status = outer[2];
        let id = self
            .session
            .as_ref()
            .map(|s| s.id.chars().take(8).collect::<String>())
            .unwrap_or("—".into());
        let state = if self.busy {
            "running".to_string()
        } else {
            self.session
                .as_ref()
                .map(|s| format!("{:?}", s.status))
                .unwrap_or("ready".into())
        };
        let status = if self.mode == Mode::Chat {
            if let Some((_, message)) = &self.copy_feedback {
                transcript::ellipsize(message, outer[2].width as usize)
            } else {
                let input = self
                    .usage
                    .as_ref()
                    .and_then(|u| u.input_tokens)
                    .map(|n| n.to_string())
                    .unwrap_or("not provided".into());
                let rest = format!("{state} | ID:{id} | Context input: {input}");
                let available = (outer[2].width as usize).saturating_sub(rest.width() + 3);
                let mut model = String::new();
                for c in self.model.chars() {
                    let next = format!("{model}{c}");
                    if next.width() > available {
                        break;
                    }
                    model = next;
                }
                format!("{model} | {rest}")
            }
        } else {
            format!(
                "Auto refresh: 2s | F1 Help | {} | {}",
                self.status, self.refresh_status
            )
        };
        f.render_widget(
            Paragraph::new(status).style(Style::default().fg(Color::Gray)),
            outer[2],
        );
        if let Some(menu) = &mut self.menu {
            let width = all.width.min(90);
            // Keep single-line hit targets and wrap the selected operation separately.
            let details = match menu.rows.get(menu.selected) {
                Some((_, Choice::DecisionDraft(choice))) if width > 4 => markdown::wrap(
                    vec![
                        Line::raw(format!("{} · {}", choice.action(), choice.target())),
                        Line::raw(choice.question_id().to_owned()),
                        Line::raw(transcript::one_line(&choice.title, usize::MAX)),
                    ],
                    usize::from(width - 2),
                ),
                _ => vec![],
            };
            let extra = if details.is_empty() || all.height < 8 {
                0
            } else {
                (details.len() + 1).min(usize::from(all.height - 6)) as u16
            };
            let height = (all.height.saturating_sub(2) as usize)
                .min(menu.rows.len() + 2 + usize::from(extra)) as u16;
            let area = Rect::new(
                all.x + (all.width - width) / 2,
                all.y + (all.height - height) / 2,
                width,
                height,
            );
            f.render_widget(Clear, area);
            let area = Rect {
                height: height.saturating_sub(extra),
                ..area
            };
            menu.area = area;
            if extra > 0 {
                f.render_widget(
                    Paragraph::new(details)
                        .style(Style::default().fg(Color::Cyan))
                        .block(
                            Block::default()
                                .borders(Borders::LEFT | Borders::RIGHT | Borders::BOTTOM),
                        ),
                    Rect::new(area.x, area.bottom(), width, extra),
                );
            }
            let mut block = Block::default()
                .borders(Borders::ALL)
                .title(menu.title.as_str());
            let delete_label = "[ Delete selected ]";
            let delete_width = delete_label.width() as u16;
            menu.delete_button = Rect::default();
            if menu.is_session_picker() && area.height >= 3 && area.width >= delete_width + 2 {
                menu.delete_button = Rect::new(area.x + 1, area.bottom() - 1, delete_width, 1);
                block = block
                    .title_bottom(Line::styled(delete_label, Style::default().fg(Color::Cyan)));
            }
            let mut state = ListState::default().with_selected(Some(menu.selected));
            *state.offset_mut() = menu.offset;
            f.render_stateful_widget(
                List::new(
                    menu.rows
                        .iter()
                        .map(|(label, _)| ListItem::new(label.as_str())),
                )
                .block(block)
                .highlight_style(Style::default().bg(Color::DarkGray)),
                area,
                &mut state,
            );
            menu.offset = state.offset();
        }
    }
    fn draw_browser(&mut self, f: &mut ratatui::Frame, area: Rect) {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Min(0)])
            .split(area);
        let mut x = rows[0].x;
        let limit = rows[0].right().saturating_sub(8);
        let mut start = 0;
        let needed = TABS[..=self.tab]
            .iter()
            .enumerate()
            .map(|(i, (icon, name))| self.category_label(i, icon, name).width() as u16 + 2)
            .sum::<u16>();
        if needed > limit.saturating_sub(x) {
            start = self.tab;
        }
        for (i, (icon, name)) in TABS.iter().enumerate().skip(start) {
            let label = self.category_label(i, icon, name);
            let width = label.width() as u16 + 2;
            if x + width > limit {
                break;
            }
            let rect = Rect::new(x, rows[0].y, width, rows[0].height);
            self.regions.categories.push((rect, i));
            f.render_widget(
                Paragraph::new(label).style(if i == self.tab {
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                }),
                rect,
            );
            x += width;
        }
        self.regions.more = Rect::new(
            limit.max(rows[0].x),
            rows[0].y,
            rows[0].width.min(8),
            rows[0].height,
        );
        f.render_widget(Paragraph::new(" More ▾"), self.regions.more);
        let columns = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length(if self.maximized {
                    0
                } else if self.collapsed {
                    3
                } else {
                    rows[1]
                        .width
                        .div_ceil(4)
                        .clamp(18, 36)
                        .min(rows[1].width / 2)
                }),
                Constraint::Min(0),
            ])
            .split(rows[1]);
        self.regions.list = columns[0];
        self.regions.collapse = Rect::new(
            columns[0].right().saturating_sub(3),
            columns[0].y,
            columns[0].width.min(3),
            columns[0].height.min(1),
        );
        if !self.maximized {
            if self.collapsed {
                f.render_widget(Paragraph::new(" ▶"), columns[0]);
            } else {
                let items = self
                    .visible()
                    .iter()
                    .map(|d| {
                        ListItem::new(format!(
                            "{}{} {}",
                            if self.icons { icon(d) } else { "" },
                            d.id.as_deref().unwrap_or(""),
                            d.title
                        ))
                    })
                    .collect::<Vec<_>>();
                self.list_state.select(if items.is_empty() {
                    None
                } else {
                    Some(self.selected.min(items.len() - 1))
                });
                let border = if self.focus == Focus::Documents {
                    Color::Cyan
                } else {
                    Color::DarkGray
                };
                f.render_stateful_widget(
                    List::new(items)
                        .block(
                            Block::default()
                                .borders(Borders::ALL)
                                .border_style(Style::default().fg(border))
                                .title("Documents"),
                        )
                        .highlight_style(Style::default().bg(Color::DarkGray)),
                    columns[0],
                    &mut self.list_state,
                );
                f.render_widget(Paragraph::new(" ◀"), self.regions.collapse);
            }
        }
        let title = self
            .visible()
            .get(self.selected)
            .map(|d| match self.docs.review_state(&d.path) {
                Some(state) => format!("Summary ({state}) · {}", d.title),
                None => d.title.clone(),
            })
            .unwrap_or("No documents".into());
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(if self.focus == Focus::Content {
                Color::Cyan
            } else {
                Color::DarkGray
            }))
            .title(title);
        let inner = block.inner(columns[1]);
        f.render_widget(block, columns[1]);
        self.regions.maximize = Rect::new(
            columns[1].right().saturating_sub(11).max(columns[1].x),
            columns[1].y,
            columns[1].width.min(11),
            columns[1].height.min(1),
        );
        f.render_widget(
            Paragraph::new(if self.maximized {
                "[ Restore ]"
            } else {
                "[ Maximize]"
            }),
            self.regions.maximize,
        );
        self.regions.content = Rect::new(
            inner.x,
            inner.y,
            inner.width.saturating_sub(1),
            inner.height,
        );
        let width = self.regions.content.width as usize;
        if let Some(doc) = self.visible().get(self.selected) {
            let key = (format!("{}:{}", doc.path, doc.hash), width);
            if self.doc_cache != key {
                self.document = markdown::render(&doc.body, width);
                self.doc_cache = key;
            }
        } else {
            self.document = markdown::render("No records in this view.", width);
            self.doc_cache = (String::new(), 0);
        }
        self.scroll = self.scroll.min(
            self.document
                .lines
                .len()
                .saturating_sub(inner.height as usize),
        );
        f.render_widget(
            Paragraph::new(
                self.document
                    .lines
                    .iter()
                    .skip(self.scroll)
                    .take(inner.height as usize)
                    .cloned()
                    .collect::<Vec<_>>(),
            ),
            self.regions.content,
        );
        self.draw_scrollbar(f, inner, self.document.lines.len(), self.scroll);
    }
    fn category_label(&self, i: usize, icon: &str, name: &str) -> String {
        format!(
            "{}{}{}",
            if i < 9 {
                format!("{} ", i + 1)
            } else {
                String::new()
            },
            if self.icons {
                format!("{icon} ")
            } else {
                String::new()
            },
            name
        )
    }
    fn draw_scrollbar(&mut self, f: &mut ratatui::Frame, area: Rect, len: usize, position: usize) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        self.regions.bar = Rect::new(area.right() - 1, area.y, 1, area.height);
        // The widget's content length is the number of possible top-row positions.
        let positions = len.saturating_sub(area.height as usize) + 1;
        let mut state = ScrollbarState::new(positions)
            .position(position)
            .viewport_content_length(area.height as usize);
        f.render_stateful_widget(
            Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .begin_symbol(None)
                .end_symbol(None),
            self.regions.bar,
            &mut state,
        );
    }
    fn draw_completion(&mut self, f: &mut ratatui::Frame) {
        if self.focus != Focus::Composer || self.menu.is_some() {
            return;
        }
        let Some(popup) = &mut self.completion else {
            return;
        };
        let available = self.regions.transcript.height;
        if available < 3 {
            popup.area = Rect::default();
            return;
        }
        let height = (popup.items.len().clamp(1, 8) as u16 + 2).min(available);
        popup.area = Rect::new(
            self.regions.composer.x,
            self.regions.composer.y.saturating_sub(height),
            self.regions.composer.width,
            height,
        );
        let count = height.saturating_sub(2) as usize;
        if popup.selected < popup.offset {
            popup.offset = popup.selected;
        }
        if popup.selected >= popup.offset + count {
            popup.offset = popup.selected + 1 - count;
        }
        let width = popup.area.width.saturating_sub(2) as usize;
        let rows = if popup.items.is_empty() {
            vec![ListItem::new(if popup.file_searching {
                "Searching project files…"
            } else if popup.file_query.as_deref() == Some("") {
                "Type a filename or path"
            } else if popup.file_query.is_some() {
                "No matching project files · Esc dismisses"
            } else if completion::answer_argument(&self.input).is_some() {
                "No eligible matching questions in this Chat · Esc dismisses"
            } else if popup.skill {
                "No valid matching Skills · /skills lists errors"
            } else {
                "No matching commands · Esc dismisses"
            })]
        } else {
            popup
                .items
                .iter()
                .skip(popup.offset)
                .take(count)
                .enumerate()
                .map(|(i, item)| {
                    ListItem::new(transcript::one_line(
                        format!("{}  {}", item.value, item.description).trim_end(),
                        width,
                    ))
                    .style(if popup.offset + i == popup.selected {
                        Style::default().fg(Color::Black).bg(Color::Cyan)
                    } else {
                        Style::default().fg(Color::White)
                    })
                })
                .collect()
        };
        let title = format!(
            "{} · ↑↓ select · Tab/Enter insert · Esc close",
            if popup.file_query.is_some() {
                "Project files"
            } else if completion::answer_argument(&self.input).is_some() {
                "Questions in this Chat"
            } else if popup.skill {
                "Skills"
            } else {
                "Commands"
            }
        );
        f.render_widget(Clear, popup.area);
        f.render_widget(
            List::new(rows)
                .block(Block::default().borders(Borders::ALL).title(title))
                .style(Style::default().bg(Color::Black)),
            popup.area,
        );
    }
    fn layout_chat(&mut self, area: Rect, input_rows: usize) -> [Rect; 4] {
        let height = ((input_rows + 2) as u16)
            .clamp(3, area.height.div_ceil(3).max(3))
            .min(area.height);
        let height = if let Some(prompt) = &self.approval {
            area.height.min(prompt.height(area.width))
        } else {
            height
        };
        let progress_height =
            u16::from(self.busy || self.progress.visible() || self.rewind_draft.is_some())
                .min(area.height.saturating_sub(height));
        let transcript_height = area
            .height
            .saturating_sub(height)
            .saturating_sub(progress_height);
        let key = (
            self.messages.revision,
            area.width.saturating_sub(1) as usize,
        );
        if self.chat_cache != key {
            self.selected_block = None;
            let source = self
                .rewind
                .as_ref()
                .map_or(&self.messages, |rewind| &rewind.preview);
            (self.transcript, self.chat_headers) = source.render(key.1);
            self.chat_cache = key;
        }
        if let Some(rewind) = &self.rewind {
            self.follow = false;
            if let Some(&(row, _)) = self
                .chat_headers
                .iter()
                .find(|(_, id)| Some(*id) == rewind.preview.highlighted)
            {
                self.transcript_scroll = row.saturating_sub(1);
            }
        } else if transcript_height > 0
            && let Some(id) = self.pending_session_list.take()
            && let Some(&(row, _)) = self.chat_headers.iter().find(|(_, entry)| *entry == id)
        {
            self.transcript_scroll = row;
            self.follow = row
                >= self
                    .transcript
                    .lines
                    .len()
                    .saturating_sub(transcript_height as usize);
        }
        // Reserve the hint only while reading history, keeping at least one content row.
        // Resolve following before layout so reaching the bottom removes the hint in one frame.
        let mut hint_height =
            u16::from(self.rewind.is_none() && !self.follow && transcript_height > 1);
        let max = self
            .transcript
            .lines
            .len()
            .saturating_sub((transcript_height - hint_height) as usize);
        if self.rewind.is_none()
            && !self.follow
            && transcript_height > 0
            && self.transcript_scroll >= max
        {
            self.latest();
            hint_height = 0;
        }
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(0),
                Constraint::Length(hint_height),
                Constraint::Length(progress_height),
                Constraint::Length(height),
            ])
            .areas(area)
    }
    fn draw_chat(&mut self, f: &mut ratatui::Frame, area: Rect) {
        let width = area.width.saturating_sub(2).max(1) as usize;
        let (input, caret) = self.input.layout(width);
        if self.chat_rows[0].x != area.x
            || self.chat_rows[0].y != area.y
            || self.chat_rows[0].width != area.width
            || self.chat_rows[3].bottom() != area.bottom()
        {
            self.selection = None;
        }
        // Keep the drawn rows and scroll position stable while provider events update the transcript.
        if self.selection.is_none() {
            self.chat_rows = self.layout_chat(area, input.len());
        }
        let rows = self.chat_rows;
        self.regions.transcript = Rect::new(
            rows[0].x,
            rows[0].y,
            rows[0].width.saturating_sub(1),
            rows[0].height,
        );
        self.regions.back_to_bottom = Rect::new(
            rows[1].x,
            rows[1].y,
            rows[1].width.saturating_sub(1),
            rows[1].height,
        );
        self.regions.composer = rows[3];
        f.render_widget(
            Paragraph::new(transcript::ellipsize(
                "Back to bottom · Esc",
                self.regions.back_to_bottom.width as usize,
            ))
            .alignment(Alignment::Center)
            .style(Style::default().fg(Color::Cyan)),
            self.regions.back_to_bottom,
        );
        let cancel_hint = self.follow
            && self.focus == Focus::Composer
            && self.completion.is_none()
            && self.menu.is_none();
        let cancel_hint = cancel_hint && self.approval.is_none();
        let progress = if self.rewind_draft.is_some() && !self.busy {
            transcript::ellipsize(
                "Editing checkpoint · Enter branches · Esc cancels",
                rows[2].width as usize,
            )
        } else {
            self.progress.line(rows[2].width as usize, cancel_hint)
        };
        f.render_widget(
            Paragraph::new(progress).style(Style::default().fg(Color::Gray)),
            rows[2],
        );
        if self.selection.is_none() {
            let max = self.transcript_max_scroll();
            self.transcript_scroll = if self.follow {
                max
            } else {
                self.transcript_scroll.min(max)
            };
        }
        f.render_widget(
            Paragraph::new(
                self.transcript
                    .lines
                    .iter()
                    .skip(self.transcript_scroll)
                    .take(rows[0].height as usize)
                    .cloned()
                    .collect::<Vec<_>>(),
            ),
            self.regions.transcript,
        );
        if let Some(selection) = &self.selection {
            selection.paint(&self.transcript, self.transcript_scroll, f.buffer_mut());
        }
        if let Some(block) = &self.selected_block {
            block.paint(
                &self.transcript,
                self.regions.transcript,
                self.transcript_scroll,
                f.buffer_mut(),
            );
        }
        self.draw_scrollbar(
            f,
            rows[0],
            self.transcript.lines.len(),
            self.transcript_scroll,
        );
        if let Some(prompt) = &mut self.approval {
            self.regions.composer = Rect::default();
            prompt.draw(f, rows[3]);
            return;
        }
        let bg = Style::default().bg(Color::DarkGray).fg(Color::White);
        f.render_widget(Block::default().style(bg), rows[3]);
        if let Some(rewind) = &self.rewind {
            f.render_widget(
                Paragraph::new(vec![
                    Line::raw(format!(
                        " Rewind · {} of {}",
                        rewind.selected + 1,
                        rewind.indices.len()
                    )),
                    Line::raw(" ← Earlier · → Later · Enter Edit · Esc Back"),
                    Line::raw(
                        rewind
                            .error
                            .as_deref()
                            .unwrap_or(" Vault files and completed operations stay as recorded."),
                    ),
                ])
                .style(bg),
                rows[3],
            );
            return;
        }
        let mut x = rows[3].x;
        for (index, image) in self.attachments.iter().enumerate() {
            let label = format!(" [Image {} · {} ×] ", index + 1, image.label());
            let width = (label.width() as u16).min(rows[3].right().saturating_sub(x));
            let chip = Rect::new(x, rows[3].y, width, rows[3].height.min(1));
            if width > 0 {
                f.render_widget(Paragraph::new(label).style(bg.fg(Color::Cyan)), chip);
                self.regions.image_buttons.push((chip, index));
            }
            x = x.saturating_add(width);
        }
        if self.draft_read_pending {
            f.render_widget(
                Paragraph::new(" Reading input… ").style(bg.fg(Color::Yellow)),
                Rect::new(
                    x,
                    rows[3].y,
                    rows[3].right().saturating_sub(x),
                    rows[3].height.min(1),
                ),
            );
        }
        let inner = Rect::new(
            rows[3].x.saturating_add(1),
            rows[3].y.saturating_add(1),
            rows[3].width.saturating_sub(2),
            rows[3].height.saturating_sub(2),
        );
        if caret.0 < self.editor_offset {
            self.editor_offset = caret.0;
        }
        if caret.0 >= self.editor_offset + inner.height as usize {
            self.editor_offset = caret
                .0
                .saturating_sub(inner.height.saturating_sub(1) as usize);
        }
        let lines = input
            .iter()
            .skip(self.editor_offset)
            .take(inner.height as usize)
            .map(|row| {
                if let Some(selection) = &self.composer_selection {
                    let start = selection.start.max(row.start);
                    let end = selection.end.min(row.end);
                    if start < end {
                        return Line::from(vec![
                            Span::raw(&self.input.text[row.start..start]),
                            Span::styled(
                                &self.input.text[start..end],
                                Style::default().fg(Color::Black).bg(Color::Cyan),
                            ),
                            Span::raw(&self.input.text[end..row.end]),
                        ]);
                    }
                }
                Line::raw(&self.input.text[row.clone()])
            })
            .collect::<Vec<_>>();
        f.render_widget(Paragraph::new(lines).style(bg), inner);
        if self.input.text.is_empty() {
            f.render_widget(
                Paragraph::new(
                    "Message…  / commands · $ Skills · @ files · ↑ history · Ctrl+T details",
                )
                .style(bg.fg(Color::Gray)),
                inner,
            );
        }
        self.draw_completion(f);
        if self.focus == Focus::Composer
            && self.menu.is_none()
            && inner.width > 0
            && inner.height > 0
        {
            f.set_cursor_position((
                inner.x + (caret.1 as u16).min(inner.width - 1),
                inner.y + caret.0.saturating_sub(self.editor_offset) as u16,
            ));
        }
    }
}
fn icon(doc: &Document) -> &'static str {
    match doc.kind.as_str() {
        "brd" => "📋 ",
        "prd" => "🎯 ",
        "requirement" => "🧩 ",
        "question" => "❓ ",
        "person" => "👤 ",
        "iteration" | "milestone" => "📅 ",
        "pbi" => "🗂️ ",
        "risk" => "⚠️ ",
        "material_review" => "🔎 ",
        "change" => "🔁 ",
        "uat" => "☑️ ",
        "release" => "🚀 ",
        "benefit" => "📈 ",
        "test_case" | "testcase" | "test_run" => "✅ ",
        "agent_run" | "agent_run_index" | "Skill" => "🤖 ",
        "context" | "term" | "glossary" => "📚 ",
        "system" | "system_analysis" => "🏗️ ",
        _ => "📄 ",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ctrl(app: &mut App, c: char) -> Command {
        app.event(Event::Key(KeyEvent::new(
            KeyCode::Char(c),
            KeyModifiers::CONTROL,
        )))
    }
    fn buffer_text(buffer: &ratatui::buffer::Buffer) -> String {
        (0..buffer.area.height)
            .map(|y| buffer_row(buffer, y))
            .collect()
    }
    fn buffer_row(buffer: &ratatui::buffer::Buffer, y: u16) -> String {
        let mut row = String::new();
        let mut x = 0;
        while x < buffer.area.width {
            let symbol = buffer[(x, y)].symbol();
            row.push_str(symbol);
            x += symbol.width().max(1) as u16;
        }
        row
    }

    #[test]
    fn double_click_copies_a_wrapped_block_and_preserves_the_composer() {
        let mut app = App::new(vec![]);
        app.switch(Mode::Chat);
        let prose = "中文 click this paragraph across multiple terminal rows";
        app.append(prose);
        app.input.insert("Existing draft");
        draw(&mut app, 35, 16);
        let row = app
            .transcript
            .lines
            .iter()
            .position(|line| line.to_string().contains("中文"))
            .unwrap();
        let point = Rect::new(
            app.regions.transcript.x + 1,
            app.regions.transcript.y + (row - app.transcript_scroll) as u16,
            1,
            1,
        );
        let click = |app: &mut App| {
            assert_eq!(
                app.event(mouse(MouseEventKind::Down(MouseButton::Left), point)),
                Command::None
            );
            app.event(mouse(MouseEventKind::Up(MouseButton::Left), point))
        };
        assert_eq!(click(&mut app), Command::None);
        assert_eq!(click(&mut app), Command::CopyText(prose.into()));
        assert!(app.selected_block.is_some());
        assert_eq!(app.input.text, "Existing draft");
        assert_eq!(app.focus, Focus::Composer);
    }

    #[test]
    fn escape_twice_previews_checkpoints_with_left_and_right_and_restores_scroll() {
        let cfg = crate::session_contract::config(
            "http://127.0.0.1:9/v1".into(),
            crate::config::Protocol::ChatCompletions,
        );
        let mut session = Session::new(&cfg, "workflow").unwrap();
        session.history = vec![
            serde_json::json!({"role":"user","content":"First checkpoint\n\n[Application source locator: 01_Sources/Assets/USER-1.txt; SHA256: test; answer target: none]"}),
            serde_json::json!({"role":"assistant","content":"Later reply\n\n".repeat(3_100)}),
            serde_json::json!({"role":"user","content":"Second checkpoint\n\n[Application source locator: 01_Sources/Assets/USER-2.md; SHA256: test; answer target: none]"}),
            serde_json::json!({"role":"assistant","content":"Latest reply\n\n".repeat(20)}),
        ];
        let mut app = App::new(vec![]);
        app.switch(Mode::Chat);
        app.resume_chat(&session);
        app.session = Some(session);
        draw(&mut app, 75, 14);
        key(&mut app, KeyCode::PageUp);
        let reading = app.transcript_scroll;
        assert!(!app.follow);
        assert_eq!(key(&mut app, KeyCode::Esc), Command::None);
        assert!(app.rewind.is_none());
        assert_eq!(key(&mut app, KeyCode::Esc), Command::None);
        assert_eq!(app.rewind.as_ref().unwrap().selected, 1);
        assert!(buffer_text(&draw(&mut app, 75, 14)).contains("Second checkpoint"));
        key(&mut app, KeyCode::Left);
        assert!(buffer_text(&draw(&mut app, 75, 14)).contains("First checkpoint"));
        assert_eq!(key(&mut app, KeyCode::Enter), Command::EditCheckpoint(0));
        key(&mut app, KeyCode::Right);
        assert_eq!(key(&mut app, KeyCode::Enter), Command::EditCheckpoint(2));
        key(&mut app, KeyCode::Esc);
        assert!(!app.follow && app.rewind.is_none());
        assert_eq!(app.transcript_scroll, reading);
        assert!(app.input.text.is_empty());
    }
    #[test]
    fn no_output_recovery_is_visible_when_reopening_chat() {
        let cfg = crate::session_contract::config(
            "http://127.0.0.1:9/v1".into(),
            crate::config::Protocol::Responses,
        );
        let mut session = Session::new(&cfg, "workflow").unwrap();
        session.status = crate::runtime::Status::Failed;
        session.error = Some(format!(
            "No output from the provider. Review saved work, then use /continue or pm-agent chat --session {}",
            session.id
        ));
        let mut app = App::new(vec![]);
        app.switch(Mode::Chat);
        app.resume_chat(&session);
        app.session = Some(session);
        let visible = buffer_text(&draw(&mut app, 100, 25));
        assert!(
            visible.contains("No output") && visible.contains("/continue"),
            "{visible}"
        );
    }

    #[test]
    fn expanded_failures_preserve_literal_file_paths_and_multiline_causes() {
        let mut a = App::new(vec![]);
        a.switch(Mode::Chat);
        let path = "90_Agent/**legacy**/policy_[v1].md";
        let diagnostic = format!(
            "Failed: Load Agent guidance\nFile: {path}\nCause: No such file or directory (os error 2)\nNext: Restore the missing guidance file."
        );
        a.provider_event(crate::provider::Event::Notice(diagnostic));
        let collapsed = buffer_text(&draw(&mut a, 100, 30));
        assert!(collapsed.contains("Failed"));
        assert!(collapsed.contains("os error 2"));
        assert!(!collapsed.contains("Restore the missing guidance file"));
        ctrl(&mut a, 't');
        let expanded = buffer_text(&draw(&mut a, 100, 30));
        assert!(
            expanded.contains(path),
            "Path changed in rendered diagnostics: {expanded}"
        );
        assert!(expanded.contains("No such file or directory (os error 2)"));
        assert!(expanded.contains("Restore the missing guidance file"));
    }
    #[test]
    fn execution_progress_stays_above_input_while_reading_and_never_enters_history() {
        use crate::provider::{Call, Event as ProviderEvent};
        use serde_json::json;
        let mut a = App::new(vec![]);
        a.switch(Mode::Chat);
        a.model = "fixture-model".into();
        a.append(&"Earlier reply\n\n".repeat(40));
        a.input.insert("Unsent 中文 draft");
        a.start_operation();
        a.provider_event(ProviderEvent::Progress {
            phase: crate::execution::Phase::WaitingForModel,
            message: "Waiting for model response".into(),
        });
        draw(&mut a, 90, 24);
        a.follow = false;
        a.transcript_scroll = 0;
        let call = Call {
            execution_id: None,
            id: "search-fixture".into(),
            name: "search_documents".into(),
            arguments: json!({"query":"付款"}).to_string(),
        };
        a.provider_event(ProviderEvent::Tool {
            call: call.clone(),
            state: crate::execution::ToolState::Running,
            result: None,
        });
        let buffer = draw(&mut a, 90, 24);
        let progress_y = a.regions.composer.y - 1;
        let row = buffer_row(&buffer, progress_y);
        assert!(
            row.contains("Search documents by keyword “付款”"),
            "{row:?}"
        );
        assert!(!row.contains("Esc cancel"));
        assert_eq!(a.transcript_scroll, 0);
        assert!(!a.follow);
        assert_eq!(a.input.text, "Unsent 中文 draft");
        assert!(!a.output.contains("Waiting for model response"));
        assert!(
            !a.messages
                .render(90)
                .0
                .lines
                .iter()
                .any(|l| l.to_string().contains("Waiting for model response"))
        );

        a.provider_event(ProviderEvent::Tool {call,state:crate::execution::ToolState::ResultRecorded,result:Some(json!([{"title":"付款流程","path":"付款.md"},{"title":"Refund rules","path":"refund.md"},{"title":"Gateway integration","path":"gateway.md"},{"title":"Receipts","path":"receipts.md"}]).to_string())});
        a.follow = true;
        let collapsed = draw(&mut a, 90, 24);
        let visible = buffer_text(&collapsed);
        assert!(visible.contains("4 documents found"));
        assert!(visible.contains("付款流程"));
        assert!(visible.contains("Unsent 中文 draft"));
        a.messages.toggle_all();
        let expanded = draw(&mut a, 90, 32);
        assert!(buffer_text(&expanded).contains("Receipts"));
        assert!(!buffer_text(&expanded).contains("\"path\""));

        // Optional actual terminal-buffer capture, using synthetic data only.
        if let Some(path) = std::env::var_os("PM_TEST_CHAT_CAPTURE") {
            let capture = |buffer: &ratatui::buffer::Buffer| {
                (0..buffer.area.height)
                    .map(|y| buffer_row(buffer, y).trim_end().to_owned())
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            std::fs::write(
                path,
                format!(
                    "SYNTHETIC CHAT — COLLAPSED\n{}\n\nSYNTHETIC CHAT — EXPANDED\n{}\n",
                    capture(&collapsed),
                    capture(&expanded)
                ),
            )
            .unwrap();
        }
        a.provider_event(ProviderEvent::Execution(
            crate::runtime::Status::WaitingClarification,
        ));
        assert!(buffer_text(&draw(&mut a, 90, 24)).contains("Waiting for clarification"));
        a.progress.cancel();
        a.provider_event(ProviderEvent::Text("Late response text".into()));
        a.provider_event(ProviderEvent::Execution(crate::runtime::Status::Cancelled));
        assert!(buffer_text(&draw(&mut a, 90, 24)).contains("Stopping"));
        a.progress.session(&crate::runtime::Status::WaitingApproval);
        a.busy = false;
        assert!(buffer_text(&draw(&mut a, 90, 24)).contains("Waiting for approval"));
        assert!(!a.progress.tick(std::time::Instant::now()));
        for (width, height) in [(1, 1), (2, 2), (15, 6), (30, 8)] {
            draw(&mut a, width, height);
        }
        a.reset_chat();
        assert!(!a.progress.visible());
    }
    fn paste_image(app: &mut App) -> String {
        let image = crate::chat_images::Image::from_rgba(2, 1, &[255; 8]).unwrap();
        let id = image.id.clone();
        let ticket = app.start_draft_read();
        app.finish_draft_read(
            ticket,
            Ok(crate::chat_images::ClipboardContent::Image(image)),
        );
        id
    }
    #[test]
    fn transcript_mouse_actions_preserve_immediate_editing_and_reading_position() {
        let mut a = App::new(vec![]);
        a.switch(Mode::Chat);
        a.append(&"History\n\n".repeat(60));
        a.input.insert("before suffix");
        a.input.cursor = "before".len();
        draw(&mut a, 90, 24);
        let transcript = a.regions.transcript;
        let bar = a.regions.bar;
        for (kind, area) in [
            (MouseEventKind::ScrollUp, transcript),
            (MouseEventKind::Down(MouseButton::Left), transcript),
            (MouseEventKind::Down(MouseButton::Right), transcript),
            (MouseEventKind::Down(MouseButton::Left), bar),
            (
                MouseEventKind::Drag(MouseButton::Left),
                Rect::new(bar.x, bar.y + 2, 1, 1),
            ),
            (MouseEventKind::Up(MouseButton::Left), bar),
            (MouseEventKind::Down(MouseButton::Right), bar),
        ] {
            a.event(mouse(kind, area));
            assert_eq!(a.focus, Focus::Composer);
            assert!(a.menu.is_none());
            assert_eq!(a.input.cursor, 6);
            assert_eq!(a.input.text, "before suffix");
            assert!(!a.follow);
            let offset = a.transcript_scroll;
            key(&mut a, KeyCode::Char('中'));
            assert_eq!(a.input.text, "before中 suffix");
            key(&mut a, KeyCode::Backspace);
            draw(&mut a, 90, 24);
            assert_eq!(a.transcript_scroll, offset);
        }
        ctrl(&mut a, 'w');
        assert_eq!(a.input.text, " suffix");
    }

    #[test]
    fn clicking_an_assistant_link_opens_the_file_and_keeps_the_draft() {
        let (_dir, workspace) = crate::session_contract::fixture();
        crate::workspace::atomic_write(
            &workspace.path("03_Systems/中文 service.txt").unwrap(),
            b"Service contents",
        )
        .unwrap();
        let mut app = App::new(vec![]);
        app.switch(Mode::Chat);
        app.input.insert("preserve this draft");
        app.append(&format!(
            "{}Read [中文 service](03_Systems/%E4%B8%AD%E6%96%87%20service.txt#L1).",
            "Earlier reply\n\n".repeat(30)
        ));
        let buffer = draw(&mut app, 80, 20);
        let area = app.regions.transcript;
        assert!(app.transcript_scroll > 0);
        let y = (area.y..area.bottom())
            .find(|&y| buffer_row(&buffer, y).contains("Read 中文 service"))
            .unwrap();
        // The second cell of the first wide character also belongs to the link.
        let point = Rect::new(area.x + 6, y, 1, 1);
        assert_eq!(
            app.event(mouse(MouseEventKind::Down(MouseButton::Left), point)),
            Command::None
        );
        let Command::OpenProjectLink { target, source } =
            app.event(mouse(MouseEventKind::Up(MouseButton::Left), point))
        else {
            panic!("Expected the click to select the linked path");
        };
        super::super::project_link::open(&workspace, &mut app, &target, source.as_deref()).unwrap();
        let opened = draw(&mut app, 80, 20);
        let right = app.project_files.area;
        assert!(right.x > 0 && right.right() == 80);
        assert!(app.regions.composer.right() <= right.x);
        assert!(buffer_text(&opened).contains("Service contents"));
        assert!(buffer_text(&opened).contains("preserve this draft"));
        assert_eq!(key(&mut app, KeyCode::Esc), Command::None);
        draw(&mut app, 80, 20);
        assert!(app.project_files.area.is_empty());
        assert_eq!(app.focus, Focus::Composer);
        assert_eq!(app.input.text, "preserve this draft");
        assert!(
            super::super::project_link::open(&workspace, &mut app, "%2e%2e/AGENTS.md", None)
                .is_err()
        );
    }

    #[test]
    fn project_file_tabs_switch_close_and_remember_scrolling_with_chat_visible() {
        use super::super::project_link::open;

        let (_dir, workspace) = crate::session_contract::fixture();
        let alpha = "03_Systems/alpha.txt";
        let beta = "03_Systems/beta.txt";
        let gamma = "03_Systems/gamma.txt";
        let long = "Start of alpha\n".to_owned() + &"alpha line\n".repeat(36) + "End of alpha";
        for (path, contents) in [
            (alpha, long.as_str()),
            (beta, "Beta information"),
            (gamma, "Gamma information"),
        ] {
            crate::workspace::atomic_write(&workspace.path(path).unwrap(), contents.as_bytes())
                .unwrap();
        }
        let mut app = App::new(vec![]);
        app.switch(Mode::Chat);
        app.input.insert("The draft");
        app.append("Agent answer stays on the left.");
        open(&workspace, &mut app, alpha, None).unwrap();
        draw(&mut app, 100, 22);
        key(&mut app, KeyCode::End);
        assert!(buffer_text(&draw(&mut app, 100, 22)).contains("End of alpha"));

        open(&workspace, &mut app, beta, None).unwrap();
        let opened = draw(&mut app, 100, 22);
        assert!(buffer_text(&opened).contains("Beta information"));
        let row = app.project_files.area.y + 1;
        let line = buffer_row(&opened, row);
        let col = line[..line.find("alpha").unwrap()].width() as u16;
        app.event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            Rect::new(col, row, 1, 1),
        ));
        let switched = buffer_text(&draw(&mut app, 100, 22));
        assert!(
            switched.contains("End of alpha")
                && switched.contains("Agent answer stays on the left.")
        );

        // Reopening an already open path selects its tab, preserving scroll and tab order.
        open(&workspace, &mut app, gamma, None).unwrap();
        open(&workspace, &mut app, &format!("/{alpha}#section"), None).unwrap();
        assert!(buffer_text(&draw(&mut app, 100, 22)).contains("End of alpha"));
        key(&mut app, KeyCode::Right);
        assert!(buffer_text(&draw(&mut app, 100, 22)).contains("Beta information"));
        key(&mut app, KeyCode::Delete);
        assert!(buffer_text(&draw(&mut app, 100, 22)).contains("Gamma information"));

        key(&mut app, KeyCode::Tab);
        key(&mut app, KeyCode::Char('!'));
        assert_eq!(app.input.text, "The draft!");
        assert!(buffer_text(&draw(&mut app, 100, 22)).contains("Gamma information"));
        app.event(Event::Key(KeyEvent::new(
            KeyCode::PageUp,
            KeyModifiers::CONTROL,
        )));
        assert!(buffer_text(&draw(&mut app, 100, 22)).contains("End of alpha"));
        draw(&mut app, 34, 10);
        assert!(app.project_files.area.is_empty());
        assert!(buffer_text(&draw(&mut app, 100, 22)).contains("End of alpha"));
        key(&mut app, KeyCode::F(3));
        draw(&mut app, 100, 22);
        assert!(app.project_files.area.is_empty());
        key(&mut app, KeyCode::F(3));
        assert!(buffer_text(&draw(&mut app, 100, 22)).contains("End of alpha"));

        let toggle = app.regions.files_toggle;
        key(&mut app, KeyCode::Delete);
        key(&mut app, KeyCode::Delete);
        app.event(mouse(MouseEventKind::Down(MouseButton::Left), toggle));
        draw(&mut app, 100, 22);
        assert!(!app.project_files.has_tabs());
        assert!(app.project_files.area.is_empty());
        assert_eq!(app.input.text, "The draft!");
    }

    #[test]
    fn file_divider_drag_resizes_both_panes_and_keeps_the_preferred_width() {
        use super::super::project_link::open;

        let (_dir, workspace) = crate::session_contract::fixture();
        let mut app = App::new(vec![]);
        app.switch(Mode::Chat);
        open(&workspace, &mut app, "00_Governance/Project.md", None).unwrap();
        draw(&mut app, 100, 22);
        key(&mut app, KeyCode::Tab);
        app.input.insert("Retain this Chat draft");
        app.input.cursor = 7;
        let screen = draw(&mut app, 100, 22);
        let pane = app.project_files.area;
        let divider = Rect::new(pane.x, pane.y + pane.height / 2, 1, 1);
        assert_eq!(screen[(divider.x, divider.y)].symbol(), "↔");

        let drag_to = |app: &mut App, column: u16| {
            let pane = app.project_files.area;
            let start = Rect::new(pane.x, pane.y + 3, 1, 1);
            let end = Rect::new(column, 0, 1, 1);
            for (kind, point) in [
                (MouseEventKind::Down(MouseButton::Left), start),
                (MouseEventKind::Drag(MouseButton::Left), end),
                (MouseEventKind::Up(MouseButton::Left), end),
            ] {
                assert_eq!(app.event(mouse(kind, point)), Command::None);
            }
        };

        drag_to(&mut app, 46);
        draw(&mut app, 100, 22);
        assert_eq!(app.project_files.area.width, 54);
        assert_eq!(app.regions.composer.right(), 46);
        assert_eq!(app.focus, Focus::Composer);
        assert_eq!(app.input.text, "Retain this Chat draft");
        assert_eq!(app.input.cursor, 7);
        assert!(app.selection.is_none());
        assert!(app.composer_drag.is_none());

        draw(&mut app, 48, 22);
        assert_eq!(app.project_files.area.width, 24);
        draw(&mut app, 35, 22);
        assert!(app.project_files.area.is_empty());
        draw(&mut app, 100, 22);
        assert_eq!(app.project_files.area.width, 54);

        drag_to(&mut app, 0);
        draw(&mut app, 100, 22);
        assert_eq!(app.regions.composer.right(), 24);
        drag_to(&mut app, 99);
        draw(&mut app, 100, 22);
        assert_eq!(app.project_files.area.width, 20);
        key(&mut app, KeyCode::F(3));
        draw(&mut app, 100, 22);
        assert!(app.project_files.area.is_empty());
        key(&mut app, KeyCode::F(3));
        draw(&mut app, 100, 22);
        assert_eq!(app.project_files.area.width, 20);
    }

    #[test]
    fn nested_question_preview_routes_relative_links_and_restores_the_draft_on_close() {
        use super::super::{
            answer_form::AnswerForm, project_link::open, tests::questionnaire_fixture,
        };
        let (_dir, w, _store, mut app) = questionnaire_fixture();
        app.switch(Mode::Chat);
        app.answer_form =
            Some(AnswerForm::load(&w, app.session.as_ref().unwrap(), &mut None).unwrap());
        app.event(Event::Paste("unsent answer".into()));
        let parent = "07_Decisions/Parent.md";
        for (path, body) in [
            (parent, "[Related](./Next.md)"),
            ("07_Decisions/Next.md", "# Child"),
        ] {
            crate::workspace::atomic_write(&w.path(path).unwrap(), body.as_bytes()).unwrap();
        }
        open(&w, &mut app, parent, None).unwrap();
        let click = |app: &mut App, label: &str| {
            let frame = draw(app, 100, 30);
            for row in 0..frame.area.height {
                let line = buffer_row(&frame, row);
                if let Some(index) = line.find(label) {
                    let point = Rect::new(line[..index].width() as u16, row, 1, 1);
                    app.event(mouse(MouseEventKind::Down(MouseButton::Left), point));
                    return app.event(mouse(MouseEventKind::Up(MouseButton::Left), point));
                }
            }
            panic!("Missing {label}");
        };
        let Command::OpenProjectLink { target, source } = click(&mut app, "Related") else {
            panic!("Expected a nested project link");
        };
        assert_eq!(source.as_deref(), Some(parent));
        open(&w, &mut app, &target, source.as_deref()).unwrap();
        let wide = buffer_text(&draw(&mut app, 100, 30));
        assert!(
            wide.contains("Clarification")
                && wide.contains("Child")
                && wide.contains("unsent answer")
        );
        key(&mut app, KeyCode::F(3));
        app.event(Event::Paste(" kept".into()));
        key(&mut app, KeyCode::Esc);
        assert!(!app.answer_form.as_ref().unwrap().visible);
        assert!(buffer_text(&draw(&mut app, 100, 30)).contains("Child"));
        app.answer_form.as_mut().unwrap().visible = true;
        let narrow = buffer_text(&draw(&mut app, 40, 30));
        assert!(narrow.contains("Child") && !narrow.contains("Clarification"));
        assert_eq!(app.focus, Focus::ProjectFile);
        key(&mut app, KeyCode::F(3));
        assert!(buffer_text(&draw(&mut app, 40, 30)).contains("Clarification"));
        key(&mut app, KeyCode::F(3));
        assert_eq!(buffer_text(&draw(&mut app, 40, 30)), narrow);
        let wide = buffer_text(&draw(&mut app, 100, 30));
        assert!(wide.contains("unsent answer kept") && wide.contains("Child"));
        click(&mut app, "×");
        assert!(app.project_files.has_tabs());
        click(&mut app, "×");
        assert!(app.answer_form.as_ref().unwrap().visible);
        key(&mut app, KeyCode::F(3));
        assert_eq!(app.focus, Focus::Composer);
        assert!(buffer_text(&draw(&mut app, 100, 30)).contains("unsent answer"));
    }

    #[test]
    fn browse_primary_links_keep_selection_and_reuse_file_tabs() {
        let (_dir, w) = crate::session_contract::fixture();
        let parent = "04_Requirements/BRD-ROOT.md";
        let child = "04_Requirements/Child.md";
        for (path, body) in [
            (parent, "[Related](./Child.md)"),
            (child, "[[BRD-ROOT|Parent]]"),
        ] {
            let text = crate::workspace::note(serde_json::json!({"type":"brd","title":path}), body)
                .unwrap();
            crate::workspace::atomic_write(&w.path(path).unwrap(), text.as_bytes()).unwrap();
        }
        let mut app = App::new(vec![crate::records::read(&w, parent).unwrap()]);
        let frame = draw(&mut app, 100, 24);
        let area = app.regions.content;
        let row = buffer_row(&frame, area.y);
        let x = row[..row.find("Related").unwrap()].width() as u16;
        let point = Rect::new(x, area.y, 1, 1);
        app.event(mouse(MouseEventKind::Down(MouseButton::Left), point));
        let Command::OpenProjectLink { target, source } =
            app.event(mouse(MouseEventKind::Up(MouseButton::Left), point))
        else {
            panic!("Expected a document link")
        };
        assert_eq!(source.as_deref(), Some(parent));
        super::super::project_link::open(&w, &mut app, &target, source.as_deref()).unwrap();
        assert_eq!(app.selected_path().as_deref(), Some(parent));
        assert!(buffer_text(&draw(&mut app, 100, 24)).contains("Parent"));
        assert_eq!(
            app.action(Choice::Link("wiki:BRD-ROOT".into())),
            Command::OpenProjectLink {
                target: "wiki:BRD-ROOT".into(),
                source: Some(child.into())
            }
        );
        assert_eq!(
            app.action(Choice::Link("https://example.invalid".into())),
            Command::Open("https://example.invalid".into())
        );
        draw(&mut app, 40, 20);
        assert!(app.project_files.full_width());
        key(&mut app, KeyCode::Delete);
        draw(&mut app, 40, 20);
        assert_eq!(app.focus, Focus::Content);
        assert_eq!(app.selected_path().as_deref(), Some(parent));
    }

    #[test]
    fn clicks_on_scrolled_file_preview_links_open_relative_and_wiki_targets() {
        use super::super::project_link::open;

        let (_dir, workspace) = crate::session_contract::fixture();
        let parent = "04_Requirements/Drafts/Parent.md";
        let destination = "04_Requirements/中文 目標.md";
        let wiki_path = "07_Decisions/Wiki target.md";
        let markdown_target = "../%E4%B8%AD%E6%96%87%20%E7%9B%AE%E6%A8%99.md#section";
        let text = format!(
            "{}[{}尾端]({markdown_target})\n\n[[07_Decisions/Wiki target|獨立連結]]\n",
            "Earlier content\n\n".repeat(36),
            "漢".repeat(22),
        );
        for (path, body) in [
            (parent, text.as_str()),
            (destination, "# Related file\n\nDestination body"),
            (wiki_path, "# Wiki result\n\nWiki body"),
        ] {
            crate::workspace::atomic_write(&workspace.path(path).unwrap(), body.as_bytes())
                .unwrap();
        }
        let mut app = App::new(vec![]);
        app.switch(Mode::Chat);
        app.input.insert("Draft in Chat");
        open(&workspace, &mut app, parent, None).unwrap();
        let initial = draw(&mut app, 66, 18);
        assert!(!buffer_text(&initial).contains("尾端"));
        key(&mut app, KeyCode::End);
        let frame = draw(&mut app, 66, 18);

        let link_point = |frame: &ratatui::buffer::Buffer, label: &str| {
            for row in 0..frame.area.height {
                let line = buffer_row(frame, row);
                if let Some(index) = line.find(label) {
                    // Click the second cell of the wide character.
                    let x = line[..index].width() as u16 + 1;
                    return Rect::new(x, row, 1, 1);
                }
            }
            panic!("Expected visible preview link {label}");
        };
        let click = |app: &mut App, point| {
            assert_eq!(
                app.event(mouse(MouseEventKind::Down(MouseButton::Left), point)),
                Command::None
            );
            app.event(mouse(MouseEventKind::Up(MouseButton::Left), point))
        };
        let point = link_point(&frame, "尾端");
        assert!(point.x > app.project_files.area.x);
        app.event(mouse(MouseEventKind::Down(MouseButton::Left), point));
        app.event(mouse(MouseEventKind::Drag(MouseButton::Left), point));
        assert_eq!(
            app.event(mouse(MouseEventKind::Up(MouseButton::Left), point)),
            Command::None
        );
        let Command::OpenProjectLink { target, source } = click(&mut app, point) else {
            panic!("Expected the wrapped preview link to be clickable");
        };
        assert_eq!(target, markdown_target);
        assert_eq!(source.as_deref(), Some(parent));
        open(&workspace, &mut app, &target, source.as_deref()).unwrap();
        assert!(buffer_text(&draw(&mut app, 66, 18)).contains("Destination body"));

        key(&mut app, KeyCode::Left);
        let frame = draw(&mut app, 66, 18);
        let point = link_point(&frame, "獨立連結");
        let Command::OpenProjectLink { target, source } = click(&mut app, point) else {
            panic!("Expected the wiki link to be clickable");
        };
        assert_eq!(target, "wiki:07_Decisions/Wiki target");
        open(&workspace, &mut app, &target, source.as_deref()).unwrap();
        assert!(buffer_text(&draw(&mut app, 66, 18)).contains("Wiki body"));
        assert_eq!(app.input.text, "Draft in Chat");
        assert!(open(&workspace, &mut app, "../../../AGENTS.md", Some(parent)).is_err());
    }

    #[test]
    fn transcript_drag_highlights_whole_graphemes_and_copies_the_frozen_stream() {
        let mut app = App::new(vec![]);
        app.switch(Mode::Chat);
        app.start_operation();
        app.append(&"History\n\n".repeat(40));
        app.user_message("Question");
        app.append("x中👩‍💻e\u{301}Z");
        app.input.insert("unfinished draft");
        app.input.cursor = 4;
        let before = draw(&mut app, 80, 20);
        let offset = app.transcript_scroll;
        let area = app.regions.transcript;
        let y = (area.y..area.bottom())
            .find(|&y| buffer_row(&before, y).contains("x中👩‍💻e\u{301}Z"))
            .unwrap();
        let start = Rect::new(area.x + 5, y, 1, 1);
        let end = Rect::new(area.x + 2, y, 1, 1);
        assert_eq!(
            app.event(mouse(MouseEventKind::Down(MouseButton::Left), start)),
            Command::None
        );
        assert_eq!(
            app.event(mouse(MouseEventKind::Drag(MouseButton::Left), end)),
            Command::None
        );

        app.provider_event(crate::provider::Event::Text(
            "\n\nIncoming paragraph".into(),
        ));
        let selected = draw(&mut app, 80, 20);
        assert_eq!(app.transcript_scroll, offset);
        assert_eq!(buffer_row(&selected, y), buffer_row(&before, y));
        for column in [1, 3, 5] {
            assert_eq!(selected[(area.x + column, y)].bg, Color::Cyan);
        }
        assert_ne!(selected[(area.x, y)].bg, Color::Cyan);
        assert_ne!(selected[(area.x + 6, y)].bg, Color::Cyan);
        assert_eq!(
            app.event(mouse(MouseEventKind::Up(MouseButton::Left), end)),
            Command::CopyText("中👩‍💻e\u{301}".into())
        );
        assert!(app.follow && app.busy);
        assert_eq!(app.input.text, "unfinished draft");
        assert_eq!(app.input.cursor, 4);

        app.finish_copy(Ok(()));
        let after = draw(&mut app, 80, 20);
        assert!(buffer_text(&after).contains("Incoming paragraph"));
        assert!(buffer_row(&after, 19).contains("Copied to clipboard"));
        app.finish_copy(Err(anyhow::anyhow!("clipboard unavailable")));
        assert!(buffer_row(&draw(&mut app, 80, 20), 19).contains("Copy failed"));
        assert!(app.tick_chat(Instant::now() + Duration::from_secs(5)));
        assert!(!buffer_row(&draw(&mut app, 80, 20), 19).contains("Copy failed"));
    }

    #[test]
    fn resizing_or_escaping_a_drag_clears_it_without_cancelling_the_agent() {
        let mut app = App::new(vec![]);
        app.switch(Mode::Chat);
        app.start_operation();
        app.append("An answer");
        for escape in [
            Event::Resize(75, 20),
            Event::Key(KeyEvent::from(KeyCode::Esc)),
        ] {
            draw(&mut app, 80, 20);
            let area = app.regions.transcript;
            let end = Rect::new(area.x + 3, area.y, 1, 1);
            app.event(mouse(MouseEventKind::Down(MouseButton::Left), area));
            app.event(mouse(MouseEventKind::Drag(MouseButton::Left), end));
            assert_eq!(app.event(escape), Command::None);
            assert_eq!(
                app.event(mouse(MouseEventKind::Up(MouseButton::Left), end)),
                Command::None
            );
            assert!(app.busy);
        }
    }

    #[test]
    fn composer_repeats_horizontal_arrows_and_jumps_through_words_and_chinese_sentences() {
        let mut app = App::new(vec![]);
        app.switch(Mode::Chat);
        app.input.insert("alpha beta\n這是第一句。 下一句！");
        app.input.cursor = 0;
        let repeat = |code, modifiers| {
            Event::Key(KeyEvent::new_with_kind(
                code,
                modifiers,
                KeyEventKind::Repeat,
            ))
        };
        for code in [KeyCode::Right, KeyCode::Right, KeyCode::Left] {
            assert_eq!(app.event(repeat(code, KeyModifiers::NONE)), Command::None);
        }
        assert_eq!(app.input.cursor, 1);
        let alt = |code| Event::Key(KeyEvent::new(code, KeyModifiers::ALT));
        for prefix in [
            "alpha",
            "alpha beta",
            "alpha beta\n這是第一句。",
            "alpha beta\n這是第一句。 下一句！",
        ] {
            assert_eq!(app.event(alt(KeyCode::Right)), Command::None);
            assert_eq!(&app.input.text[..app.input.cursor], prefix);
        }
        app.event(repeat(KeyCode::Left, KeyModifiers::ALT));
        assert_eq!(&app.input.text[app.input.cursor..], "下一句！");
        app.event(repeat(KeyCode::Left, KeyModifiers::ALT));
        assert_eq!(&app.input.text[app.input.cursor..], "這是第一句。 下一句！");
    }

    #[test]
    fn composer_drag_and_double_click_copy_exact_draft_text() {
        let mut app = App::new(vec![]);
        app.switch(Mode::Chat);
        let text = "Head 中👩‍💻\n第二句。下一句\nfoot";
        app.input.insert(text);
        draw(&mut app, 80, 24);
        let inner = app.composer_inner();
        let start = Rect::new(inner.x + 5, inner.y, 1, 1);
        let end = Rect::new(inner.x + 7, inner.y + 1, 1, 1);
        let event = |kind, point| mouse(kind, point);
        assert_eq!(
            app.event(event(MouseEventKind::Down(MouseButton::Left), start)),
            Command::None
        );
        assert_eq!(
            app.event(event(MouseEventKind::Drag(MouseButton::Left), end)),
            Command::None
        );
        assert!(draw(&mut app, 80, 24)[(inner.x + 5, inner.y)].bg == Color::Cyan);
        assert_eq!(
            app.event(event(MouseEventKind::Up(MouseButton::Left), end)),
            Command::CopyText("中👩‍💻\n第二句。".into())
        );
        assert_eq!(
            ctrl(&mut app, 'c'),
            Command::CopyText("中👩‍💻\n第二句。".into())
        );

        let at = Rect::new(inner.x + 10, inner.y + 1, 1, 1);
        let click = |app: &mut App| {
            app.event(event(MouseEventKind::Down(MouseButton::Left), at));
            app.event(event(MouseEventKind::Up(MouseButton::Left), at))
        };
        assert_eq!(click(&mut app), Command::None);
        assert_eq!(click(&mut app), Command::CopyText("下一句".into()));
        let first = Rect::new(inner.x + 1, inner.y, 1, 1);
        let second = Rect::new(inner.x + 2, inner.y, 1, 1);
        app.event(event(MouseEventKind::Down(MouseButton::Left), first));
        app.event(event(MouseEventKind::Drag(MouseButton::Left), second));
        assert_eq!(
            app.event(event(MouseEventKind::Up(MouseButton::Left), second)),
            Command::CopyText("e".into())
        );
        assert_eq!(app.input.text, text);
    }

    #[test]
    fn file_picker_replaces_only_the_cursor_mention_and_preserves_the_surrounding_draft() {
        let mut app = App::new(vec![]);
        app.switch(Mode::Chat);
        app.input
            .insert("Earlier @old\nRead (@paymore) and keep person@example.com");
        app.input.cursor = "Earlier @old\nRead (@pay".len();
        app.refresh_completion();
        assert_eq!(app.file_query(), Some("pay"));
        assert!(!app.finish_file_search("pa", vec![]));
        assert!(app.finish_file_search(
            "pay",
            vec![completion::Item {
                value: "@\"04_Requirements/Payment rules.md\"".into(),
                description: String::new(),
            }]
        ));
        assert_eq!(key(&mut app, KeyCode::Enter), Command::None);
        let draft = "Earlier @old\nRead (@\"04_Requirements/Payment rules.md\") and keep person@example.com";
        assert_eq!(app.input.text, draft);
        assert_eq!(key(&mut app, KeyCode::Enter), Command::Submit(draft.into()));
        app.event(Event::Paste("person@example.com".into()));
        assert!(app.completion.is_none());
    }

    #[test]
    fn saved_session_rows_stay_readable_and_the_picker_selects_exact_ids() {
        let mut app = App::new(vec![]);
        app.switch(Mode::Chat);
        let newest = "01234567-89ab-cdef-0123-456789abcdef";
        let oldest = "76543210-ba98-fedc-3210-fedcba987654";
        let sessions = vec![
            (newest.into(), "2026-12-05T01:00:00+08:00".into()),
            (oldest.into(), "2026-12-04T14:00:00Z".into()),
        ];
        app.list_sessions(&sessions);
        let wide = draw(&mut app, 80, 16);
        let rows = (0..16).map(|y| buffer_row(&wide, y)).collect::<Vec<_>>();
        let first = rows.iter().position(|row| row.contains(newest)).unwrap();
        assert!(rows[first].contains("2026-12-04 17:00:00 UTC"));
        assert!(rows[first + 1].contains(oldest));

        draw(&mut app, 23, 18);
        let narrow = &app.transcript;
        let logical =
            narrow
                .lines
                .iter()
                .enumerate()
                .fold(String::new(), |mut text, (row, line)| {
                    text.push_str(&line.to_string());
                    text.push_str(narrow.separator_after(row));
                    text
                });
        assert!(logical.contains(&format!("{newest}  ·  2026-12-04 17:00:00 UTC\n{oldest}")));

        for command in ["/session", "/sessions", "/resume", "/decision-draft"] {
            app.event(Event::Paste(command.into()));
            assert!(app.completion.is_some());
            assert_eq!(
                key(&mut app, KeyCode::Enter),
                Command::Submit(command.into())
            );
        }
        app.sessions_menu(sessions.clone());
        assert_eq!(key(&mut app, KeyCode::Esc), Command::None);
        assert!(app.menu.is_none());

        for delete in [KeyCode::Delete, KeyCode::Backspace] {
            app.sessions_menu(sessions.clone());
            key(&mut app, KeyCode::Down);
            app.replace_documents(vec![]);
            assert_eq!(
                key(&mut app, delete),
                Command::ReviewSessionDeletion(oldest.into())
            );
            assert!(app.menu.is_none());
        }

        app.sessions_menu(sessions.clone());
        assert_eq!(key(&mut app, KeyCode::Down), Command::None);
        assert_eq!(
            key(&mut app, KeyCode::Enter),
            Command::ResumeSession(oldest.into())
        );

        app.sessions_menu(sessions);
        draw(&mut app, 40, 8);
        let area = app.menu.as_ref().unwrap().area;
        app.event(mouse(MouseEventKind::ScrollDown, area));
        draw(&mut app, 40, 8);
        let second = Rect::new(area.x + 1, area.y + 2, 1, 1);
        assert_eq!(
            app.event(mouse(MouseEventKind::Down(MouseButton::Left), second)),
            Command::ResumeSession(oldest.into())
        );

        app.sessions_menu(Vec::new());
        assert!(app.menu.is_none());
        assert!(buffer_text(&draw(&mut app, 80, 18)).contains("No saved sessions."));
    }

    #[test]
    fn session_picker_mouse_deletion_uses_the_clicked_row_or_selected_session() {
        let mut app = App::new(vec![]);
        app.switch(Mode::Chat);
        let sessions = (1..=8)
            .map(|id| (format!("session-{id}"), "2026-12-04T17:00:00Z".into()))
            .collect::<Vec<_>>();
        for (button, modifiers) in [
            (MouseButton::Right, KeyModifiers::NONE),
            (MouseButton::Left, KeyModifiers::CONTROL),
        ] {
            app.sessions_menu(sessions.clone());
            for _ in 0..7 {
                key(&mut app, KeyCode::Down);
            }
            draw(&mut app, 40, 8);
            let menu = app.menu.as_ref().unwrap();
            assert!(menu.offset > 0);
            let clicked_id = sessions[menu.offset].0.clone();
            assert_ne!(clicked_id, "session-8");
            assert_eq!(
                app.event(Event::Mouse(MouseEvent {
                    kind: MouseEventKind::Down(button),
                    column: menu.area.x + 1,
                    row: menu.area.y + 1,
                    modifiers,
                })),
                Command::ReviewSessionDeletion(clicked_id)
            );
        }
        app.sessions_menu(sessions);
        key(&mut app, KeyCode::Down);
        let frame = draw(&mut app, 40, 8);
        let button = app.menu.as_ref().unwrap().delete_button;
        assert_eq!(
            buffer_row(&frame, button.y)
                .chars()
                .skip(usize::from(button.x))
                .take(usize::from(button.width))
                .collect::<String>(),
            "[ Delete selected ]"
        );
        assert_eq!(
            app.event(mouse(MouseEventKind::Down(MouseButton::Left), button)),
            Command::ReviewSessionDeletion("session-2".into())
        );
    }

    #[test]
    fn resume_menu_shows_distinct_ids_for_equal_timestamps_in_a_narrow_terminal() {
        let mut app = App::new(vec![]);
        app.switch(Mode::Chat);
        let first = "01234567-89ab-cdef-0123-456789abcdef";
        let second = "76543210-ba98-fedc-3210-fedcba987654";
        let updated = "2026-12-04T17:00:00Z";
        app.sessions_menu(vec![
            (first.into(), updated.into()),
            (second.into(), updated.into()),
        ]);

        let frame = draw(&mut app, 28, 10);
        let menu = app.menu.as_ref().unwrap().area;
        assert!(buffer_row(&frame, menu.y + 1).contains(&first[..8]));
        assert!(buffer_row(&frame, menu.y + 2).contains(&second[..8]));
        assert_eq!(key(&mut app, KeyCode::Down), Command::None);
        assert_eq!(
            key(&mut app, KeyCode::Enter),
            Command::ResumeSession(second.into())
        );
    }

    #[test]
    fn long_saved_session_list_opens_at_the_heading_with_newest_rows() {
        let mut app = App::new(vec![]);
        app.switch(Mode::Chat);
        app.append(&"Earlier conversation\n\n".repeat(20));
        draw(&mut app, 80, 12);
        assert!(app.follow);
        app.list_sessions(
            &(0..30)
                .rev()
                .map(|n| {
                    (
                        format!("synthetic-session-{n:02}"),
                        "2026-12-04T17:00:00Z".into(),
                    )
                })
                .collect::<Vec<_>>(),
        );

        let frame = draw(&mut app, 80, 12);
        let top = app.regions.transcript.y;
        assert!(buffer_row(&frame, top).contains("Saved sessions"));
        assert!(buffer_row(&frame, top + 2).contains("synthetic-session-29"));
        assert!(buffer_row(&frame, top + 3).contains("synthetic-session-28"));
        assert!(!app.follow);
        assert!(!buffer_text(&frame).contains("synthetic-session-00"));

        assert_eq!(key(&mut app, KeyCode::Esc), Command::None);
        assert!(app.follow);
        assert!(buffer_text(&draw(&mut app, 80, 12)).contains("synthetic-session-00"));
    }

    #[test]
    fn clipboard_drafts_are_explicit_removable_and_acknowledged_by_identity() {
        let mut a = App::new(vec![]);
        assert_eq!(ctrl(&mut a, 'v'), Command::None);
        a.switch(Mode::Chat);
        assert_eq!(ctrl(&mut a, 'v'), Command::PasteClipboard);
        let pending = a.start_draft_read();
        assert_eq!(ctrl(&mut a, 'v'), Command::None);
        assert_eq!(key(&mut a, KeyCode::Enter), Command::None);
        assert_eq!(ctrl(&mut a, 'd'), Command::None);
        a.finish_draft_read(pending, Err(anyhow::anyhow!("Clipboard unavailable")));
        assert!(a.attachments.is_empty());
        assert!(a.status.contains("Clipboard unavailable"));
        let first = paste_image(&mut a);
        assert_eq!(ctrl(&mut a, 'd'), Command::None);
        assert_eq!(key(&mut a, KeyCode::Enter), Command::Submit(String::new()));
        assert_eq!(a.attachments.len(), 1); // Retained until runtime accepts the input.
        let second = paste_image(&mut a);
        a.provider_event(crate::provider::Event::InputAccepted {
            text: Some("Accepted clipboard image".into()),
            images: vec![(first, "2×1 PNG".into())],
        });
        assert_eq!(a.attachments[0].id, second);
        let rendered = buffer_text(&draw(&mut a, 100, 24));
        assert!(rendered.contains("Image 1 · 2×1 PNG"));
        a.event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            a.regions.image_buttons[0].0,
        ));
        // A second click before repaint must not index an already removed attachment.
        a.event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            a.regions.image_buttons[0].0,
        ));
        assert!(a.attachments.is_empty());
        paste_image(&mut a);
        ctrl(&mut a, 'x');
        assert!(a.attachments.is_empty());
        for _ in 0..5 {
            paste_image(&mut a);
        }
        assert_eq!(a.attachments.len(), crate::chat_images::MAX_IMAGES);
        for (w, h) in [(1, 1), (2, 2), (20, 7), (100, 24)] {
            draw(&mut a, w, h);
        }
        a.input.insert("draft");
        a.busy = true;
        assert_eq!(key(&mut a, KeyCode::Enter), Command::None);
        ctrl(&mut a, 'c');
        assert!(a.attachments.is_empty() && a.input.text.is_empty());
        assert!(a.busy);
    }
    #[test]
    fn attach_uses_the_full_path_and_waits_for_enter_to_send() {
        let mut app = App::new(vec![]);
        app.switch(Mode::Chat);
        app.event(Event::Paste("/attach Design/reference image.jpg".into()));
        assert_eq!(
            key(&mut app, KeyCode::Enter),
            Command::AttachImage("Design/reference image.jpg".into())
        );
        assert!(app.input.text.is_empty());
        let ticket = app.start_draft_read();
        app.event(Event::Paste("Describe the image".into()));
        assert_eq!(key(&mut app, KeyCode::Enter), Command::None);
        let image = crate::chat_images::Image::from_rgba(1, 1, &[255; 4]).unwrap();
        app.finish_draft_read(
            ticket,
            Ok(crate::chat_images::ClipboardContent::Image(image)),
        );
        assert_eq!(app.attachments.len(), 1);
        assert_eq!(
            key(&mut app, KeyCode::Enter),
            Command::Submit("Describe the image".into())
        );
    }
    #[test]
    fn late_clipboard_results_cannot_restore_cleared_drafts_and_text_paste_does_not_submit() {
        let mut a = App::new(vec![]);
        a.switch(Mode::Chat);
        let ticket = a.start_draft_read();
        ctrl(&mut a, 'c');
        a.finish_draft_read(
            ticket,
            Ok(crate::chat_images::ClipboardContent::Text("late".into())),
        );
        assert!(a.input.text.is_empty());
        a.input.insert("prefix suffix");
        a.input.cursor = 6;
        let ticket = a.start_draft_read();
        a.finish_draft_read(
            ticket,
            Ok(crate::chat_images::ClipboardContent::Text("\n中文".into())),
        );
        assert_eq!(a.input.text, "prefix\n中文 suffix");
        assert!(a.session.is_none());
        paste_image(&mut a);
        let ticket = a.start_draft_read();
        a.finish_draft_read(ticket, Err(anyhow::anyhow!("Not an image")));
        assert_eq!(a.attachments.len(), 1);
        assert_eq!(a.input.text, "prefix\n中文 suffix");
    }
    #[test]
    fn exit_requires_empty_composer_or_exact_command_and_preserves_cancellation_controls() {
        let mut a = App::new(vec![]);
        a.switch(Mode::Chat);
        a.busy = true;
        a.event(Event::Paste("unsent".into()));
        assert_eq!(ctrl(&mut a, 'd'), Command::None);
        assert_eq!(a.input.text, "unsent");
        assert_eq!(ctrl(&mut a, 'c'), Command::None);
        assert!(a.busy);
        assert_eq!(ctrl(&mut a, 'd'), Command::Quit);
        a.focus = Focus::Transcript;
        assert_eq!(ctrl(&mut a, 'd'), Command::None);
        key(&mut a, KeyCode::Esc);
        for command in ["/exit", "/quit", "/exit "] {
            a.input.clear();
            a.event(Event::Paste(command.into()));
            assert_eq!(key(&mut a, KeyCode::Enter), Command::Quit);
        }
        a.input.clear();
        a.event(Event::Paste("/exit later".into()));
        assert_eq!(key(&mut a, KeyCode::Enter), Command::None);
        assert_eq!(a.input.text, "/exit later");
    }
    #[test]
    fn autocomplete_filters_inserts_without_dispatch_and_consumes_escape_once() {
        let mut a = App::new(vec![]);
        a.switch(Mode::Chat);
        key(&mut a, KeyCode::Char('/'));
        assert!(buffer_text(&draw(&mut a, 100, 24)).contains("Commands"));
        key(&mut a, KeyCode::Char('s'));
        key(&mut a, KeyCode::Char('t'));
        assert_eq!(a.completion.as_ref().unwrap().items.len(), 2);
        key(&mut a, KeyCode::Down);
        assert_eq!(key(&mut a, KeyCode::Tab), Command::None);
        assert_eq!(a.input.text, "/stage ");
        key(&mut a, KeyCode::Char('p'));
        assert_eq!(key(&mut a, KeyCode::Enter), Command::None);
        assert_eq!(a.input.text, "/stage prd ");
        assert_eq!(
            key(&mut a, KeyCode::Enter),
            Command::Submit("/stage prd ".into())
        );
        a.busy = true;
        key(&mut a, KeyCode::Char('/'));
        assert_eq!(key(&mut a, KeyCode::Esc), Command::None);
        draw(&mut a, 80, 24);
        assert!(a.completion.is_none());
        assert_eq!(key(&mut a, KeyCode::Esc), Command::Cancel);
        ctrl(&mut a, 'c');
        a.event(Event::Paste("/approve".into()));
        assert_eq!(key(&mut a, KeyCode::Enter), Command::None);
        assert_eq!(a.input.text, "/approve ");
        assert!(a.busy);
        a.input.clear();
        a.event(Event::Paste("/sta".into()));
        a.append(&"History\n\n".repeat(40));
        draw(&mut a, 80, 24);
        a.scroll_by(false, 1);
        assert_eq!(key(&mut a, KeyCode::Esc), Command::None);
        assert!(a.completion.is_none());
        assert_eq!(key(&mut a, KeyCode::Esc), Command::Cancel);
    }
    #[test]
    fn skill_popup_mouse_scroll_and_small_windows_never_execute_or_activate_a_skill() {
        let mut a = App::new(vec![]);
        a.switch(Mode::Chat);
        a.completions = (0..12)
            .map(|n| completion::Item {
                value: format!("$skill-{n:02}"),
                description: "Synthetic Skill".into(),
            })
            .collect();
        assert_eq!(key(&mut a, KeyCode::Char('$')), Command::RefreshSkills);
        draw(&mut a, 90, 24);
        let area = a.completion.as_ref().unwrap().area;
        a.event(mouse(MouseEventKind::ScrollDown, area));
        assert_eq!(a.completion.as_ref().unwrap().selected, 1);
        let row = Rect::new(area.x + 1, area.y + 2, 1, 1);
        assert_eq!(
            a.event(mouse(MouseEventKind::Down(MouseButton::Left), row)),
            Command::None
        );
        assert_eq!(a.input.text, "$skill-01 ");
        assert!(a.session.is_none());
        ctrl(&mut a, 'c');
        a.event(Event::Paste("$missing".into()));
        assert!(a.completion.as_ref().unwrap().items.is_empty());
        assert_eq!(key(&mut a, KeyCode::Enter), Command::None);
        assert_eq!(a.input.text, "$missing");
        for (w, h) in [(1, 1), (2, 2), (15, 6), (60, 20)] {
            a.dismissed_completion = None;
            a.refresh_completion();
            draw(&mut a, w, h);
        }
    }
    #[test]
    fn mouse_and_ctrl_t_fold_details_without_hiding_replies_or_cancelling() {
        let mut a = App::new(vec![]);
        a.switch(Mode::Chat);
        a.user_message("Question");
        a.provider_event(crate::provider::Event::Reasoning(
            "EARLY_DETAIL\n\nMiddle\n\nRecent\n\nLatest".into(),
        ));
        a.append("**Readable answer**");
        a.notice("Tool status\nACTIVITY_DETAIL");
        let visible = buffer_text(&draw(&mut a, 90, 30));
        assert!(visible.contains("Readable answer"));
        assert!(!visible.contains("EARLY_DETAIL"));
        assert!(visible.contains("Latest"));
        let (row, _) = a.chat_headers[0];
        let target = Rect::new(
            a.regions.transcript.x,
            a.regions.transcript.y + row as u16,
            1,
            1,
        );
        a.event(mouse(MouseEventKind::Down(MouseButton::Left), target));
        a.event(mouse(MouseEventKind::Up(MouseButton::Left), target));
        assert!(buffer_text(&draw(&mut a, 90, 30)).contains("EARLY_DETAIL"));
        a.busy = true;
        ctrl(&mut a, 't');
        assert!(buffer_text(&draw(&mut a, 90, 30)).contains("ACTIVITY_DETAIL"));
        ctrl(&mut a, 't');
        let visible = buffer_text(&draw(&mut a, 90, 30));
        assert!(!visible.contains("EARLY_DETAIL"));
        assert!(visible.contains("Readable answer"));
        assert!(a.busy);
        assert_eq!(a.focus, Focus::Composer);
        assert!(a.follow);
        assert_eq!(key(&mut a, KeyCode::Esc), Command::Cancel);
        assert_eq!(a.focus, Focus::Composer);
    }
    #[test]
    fn input_history_respects_multiline_editing_and_restores_unsent_draft() {
        let mut a = App::new(vec![]);
        a.switch(Mode::Chat);
        a.history.remember("first");
        a.history.remember("second");
        a.event(Event::Paste("中文\ndraft".into()));
        key(&mut a, KeyCode::Up);
        assert_eq!(a.input.text, "中文\ndraft");
        key(&mut a, KeyCode::Up);
        assert_eq!(a.input.text, "second");
        key(&mut a, KeyCode::Up);
        assert_eq!(a.input.text, "first");
        key(&mut a, KeyCode::Down);
        key(&mut a, KeyCode::Down);
        assert_eq!(a.input.text, "中文\ndraft");
    }
    fn key(app: &mut App, code: KeyCode) -> Command {
        app.event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
    }

    #[test]
    fn busy_chat_sends_only_explicit_corrections_to_its_active_turn() {
        let mut app = App::new(vec![]);
        app.switch(Mode::Chat);
        app.start_operation();
        let turn = crate::steering::Turn::default();
        let turn_id = turn.id().to_owned();
        app.active_turn = Some(turn);
        app.input.insert("A normal draft");
        assert_eq!(key(&mut app, KeyCode::Enter), Command::None);
        assert_eq!(app.input.take(), "A normal draft");
        app.input.insert("/steer Revise the scope");
        assert_eq!(
            key(&mut app, KeyCode::Enter),
            Command::Steer {
                turn_id: turn_id.clone(),
                input: "/steer Revise the scope".into()
            }
        );
        app.queued_correction = Some((turn_id, "/steer Revise the scope".into()));
        app.finish_steering();
        assert_eq!(app.input.text, "/steer Revise the scope");
        assert!(app.active_turn.is_none());
    }
    fn draw(app: &mut App, width: u16, height: u16) -> ratatui::buffer::Buffer {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| app.draw(f)).unwrap();
        terminal.backend().buffer().clone()
    }
    fn mouse(kind: MouseEventKind, area: Rect) -> Event {
        Event::Mouse(crossterm::event::MouseEvent {
            kind,
            column: area.x,
            row: area.y,
            modifiers: KeyModifiers::NONE,
        })
    }
    #[test]
    fn browse_search_pages_only_matching_category_rows_and_rechecks_after_refresh() {
        let doc = |path: &str, kind: &str| Document {
            path: path.into(),
            kind: kind.into(),
            title: path.into(),
            id: None,
            hash: String::new(),
            metadata: serde_json::json!({"contexts":["billing"]}),
            body: "付款  duration_days".into(),
        };
        let mut app = App::new(vec![
            doc("02_Domain/A.md", "design"),
            doc("04_Requirements/B.md", "prd"),
            doc("04_Requirements/C.md", "prd"),
        ]);
        app.category(2);
        app.set_filter("--context billing --limit 1 --offset 1 付款  duration_days")
            .unwrap();
        assert_eq!(app.selected_path().as_deref(), Some("04_Requirements/C.md"));
        assert!(app.set_filter("--limit 0 付款").is_err());
        assert_eq!(app.selected_path().as_deref(), Some("04_Requirements/C.md"));
        app.replace_documents(vec![doc("04_Requirements/B.md", "prd")]);
        assert!(app.visible().is_empty());
        app.set_filter("--type prd 付款").unwrap();
        assert_eq!(app.selected_path().as_deref(), Some("04_Requirements/B.md"));
    }
    #[test]
    fn refresh_preserves_document_identity_category_bookmarks_and_chat_reading_state() {
        let doc = |id: &str| Document {
            path: format!("04_Requirements/BRD/{id}.md"),
            title: id.into(),
            kind: "brd".into(),
            id: Some(id.into()),
            hash: id.into(),
            metadata: serde_json::json!({}),
            body: "# Fixture\n\nBody\n\n".repeat(60),
        };
        let mut a = App::new(vec![doc("B"), doc("C")]);
        a.category(1);
        a.selected = 1;
        a.scroll = 12;
        a.category(0);
        a.selected = 1;
        a.scroll = 10;
        a.focus = Focus::Content;
        a.maximized = true;
        a.replace_documents(vec![doc("A"), doc("B"), doc("C")]);
        assert_eq!(a.selected, 2);
        assert_eq!(a.scroll, 10);
        assert!(a.maximized);
        assert_eq!(a.focus, Focus::Content);
        a.category(1);
        assert_eq!((a.selected, a.scroll), (2, 12));
        a.switch(Mode::Chat);
        a.input.insert("Draft 中文");
        a.append(&"History\n\n".repeat(40));
        draw(&mut a, 80, 24);
        a.scroll_by(false, 5);
        let reading = a.transcript_scroll;
        let history = a.output.clone();
        a.replace_documents(vec![doc("A"), doc("B"), doc("C")]);
        draw(&mut a, 80, 24);
        assert_eq!(a.mode, Mode::Chat);
        assert_eq!(a.focus, Focus::Composer);
        assert!(!a.follow);
        assert_eq!(a.transcript_scroll, reading);
        assert_eq!(a.input.text, "Draft 中文");
        assert_eq!(a.output, history);
        a.replace_documents(vec![doc("A")]);
        assert_eq!(a.selected, 0);
        assert_eq!(a.scroll, 0);
        a.refresh_error = Some("Synthetic malformed input".into());
        let rendered = draw(&mut a, 120, 24)
            .content
            .iter()
            .map(|c| c.symbol())
            .collect::<String>();
        assert!(rendered.contains("Files unavailable"));
    }
    #[test]
    fn inspection_entry_requires_a_record_preserves_drafts_and_is_browse_only() {
        let mut a = App::new(vec![]);
        assert_eq!(key(&mut a, KeyCode::F(8)), Command::None);
        a.replace_documents(vec![Document {
            path: "04_Requirements/REQ-TEST.md".into(),
            title: "Synthetic".into(),
            kind: "requirement".into(),
            id: Some("REQ-TEST".into()),
            hash: "fixture".into(),
            metadata: serde_json::json!({}),
            body: "# Synthetic".into(),
        }]);
        a.input.insert("Unsent draft 中文");
        let request = crate::inspection::Request {
            id: "REQ-TEST".into(),
            target: crate::inspection::Target::Impact,
        };
        assert_eq!(
            key(&mut a, KeyCode::F(8)),
            Command::Inspect(request.clone())
        );
        a.busy = true;
        assert_eq!(key(&mut a, KeyCode::F(8)), Command::None);
        a.busy = false;
        a.switch(Mode::Chat);
        assert_eq!(key(&mut a, KeyCode::F(8)), Command::None);
        a.switch(Mode::Browse);
        a.panel = Panel::Inspector(super::super::inspection::Inspector::new(request));
        a.read_document("04_Requirements/REQ-TEST.md");
        assert!(matches!(a.panel, Panel::Workspace));
        assert_eq!(a.input.text, "Unsent draft 中文");
    }
    #[test]
    fn delivery_entry_preserves_chat_and_blocks_while_running() {
        let mut a = App::new(vec![]);
        a.input.insert("Unfinished chat draft");
        assert_eq!(key(&mut a, KeyCode::F(7)), Command::Delivery);
        draw(&mut a, 120, 30);
        assert_eq!(
            a.event(mouse(
                MouseEventKind::Down(MouseButton::Left),
                a.regions.delivery
            )),
            Command::Delivery
        );
        a.busy = true;
        assert_eq!(key(&mut a, KeyCode::F(7)), Command::None);
        a.busy = false;
        key(&mut a, KeyCode::F(2));
        assert_eq!(key(&mut a, KeyCode::F(7)), Command::None);
        assert_eq!(a.input.text, "Unfinished chat draft");
    }
    #[test]
    fn questions_entry_preserves_unsent_chat_and_is_browse_only() {
        let mut a = App::new(vec![]);
        a.input.insert("Unsent 中文 draft");
        assert_eq!(key(&mut a, KeyCode::F(9)), Command::Questions);
        a.busy = true;
        assert_eq!(key(&mut a, KeyCode::F(9)), Command::None);
        a.busy = false;
        a.switch(Mode::Chat);
        assert_eq!(key(&mut a, KeyCode::F(9)), Command::None);
        a.switch(Mode::Browse);
        a.panel = Panel::Questions(super::super::questions::Questions::new(
            crate::clarification::Snapshot {
                loaded_at: "synthetic".into(),
                entries: vec![],
                problem: None,
            },
        ));
        draw(&mut a, 90, 24);
        assert_eq!(key(&mut a, KeyCode::Esc), Command::CloseQuestions);
        assert_eq!(a.input.text, "Unsent 中文 draft");
    }
    #[test]
    fn form_takes_focus_above_materials_and_preserves_chat_draft() {
        let dir = tempfile::tempdir().unwrap();
        let w = crate::workspace::Workspace::at(dir.path().into());
        crate::workspace::atomic_write(&w.path("00_Governance/Settings.md").unwrap(),crate::workspace::note(serde_json::json!({"type":"project_settings","title":"Settings","language":"en","document_language":"en","agent_language":"en"}),"# Settings").unwrap().as_bytes()).unwrap();
        let mut a = App::new(vec![]);
        a.input.insert("Unsent 中文 draft");
        a.panel = Panel::Materials(super::super::materials::Materials::new(
            crate::materials::Catalog {
                loaded_at: "synthetic".into(),
                entries: vec![],
                problem: None,
            },
        ));
        a.form = Some(super::super::form::Form::new(
            crate::editing::Edit::create(&w, "risk").unwrap(),
        ));
        let buffer = draw(&mut a, 100, 28);
        let text: String = buffer.content.iter().map(|c| c.symbol()).collect();
        assert!(text.contains("Edit 07_Decisions/"));
        assert_eq!(key(&mut a, KeyCode::Esc), Command::CloseEdit);
        a.form = None;
        assert_eq!(key(&mut a, KeyCode::Esc), Command::CloseMaterials);
        assert_eq!(a.input.text, "Unsent 中文 draft");
    }
    #[test]
    fn delivery_edit_routes_mouse_to_the_form_and_escape_restores_the_selected_change() {
        let dir = tempfile::tempdir().unwrap();
        let w = crate::workspace::Workspace::at(dir.path().into());
        for id in ["CHANGE-01", "CHANGE-02"] {
            let path = format!("07_Decisions/Changes/{id}.md");
            let metadata = serde_json::json!({
                "id": id, "type": "change", "title": id, "workflow_schema": "delivery-v1",
                "workflow_status": "draft"
            });
            crate::workspace::atomic_write(
                &w.path(&path).unwrap(),
                crate::workspace::note(metadata, "# Fixture")
                    .unwrap()
                    .as_bytes(),
            )
            .unwrap();
        }
        let mut app = App::new(vec![]);
        assert_eq!(key(&mut app, KeyCode::F(7)), Command::Delivery);
        app.panel = Panel::Delivery(super::super::delivery::Delivery::new(
            crate::delivery::Snapshot::load(&w),
        ));
        key(&mut app, KeyCode::Down);
        draw(&mut app, 100, 28);
        let Command::Edit(path) = key(&mut app, KeyCode::Char('e')) else {
            panic!("expected edit")
        };
        assert!(path.ends_with("/CHANGE-02.md"));
        app.form = Some(super::super::form::Form::new(
            crate::editing::Edit::load(&w, &path).unwrap(),
        ));
        assert!(buffer_text(&draw(&mut app, 100, 28)).contains(&format!("Edit {path}")));
        // The same cell is Review on the form and New on the delivery panel.
        let click = mouse(
            MouseEventKind::Down(MouseButton::Left),
            Rect::new(2, 27, 1, 1),
        );
        assert_eq!(app.event(click.clone()), Command::ReviewEdit);
        assert_eq!(key(&mut app, KeyCode::Esc), Command::CloseEdit);
        app.form = None;
        assert!(buffer_text(&draw(&mut app, 100, 28)).contains("N New"));
        assert_eq!(key(&mut app, KeyCode::Char('e')), Command::Edit(path));
        assert_eq!(app.event(click), Command::New("change".into()));
    }
    #[test]
    fn materials_entry_preserves_chat_and_is_browse_only() {
        let mut a = App::new(vec![]);
        a.input.insert("Unsent 中文 draft");
        assert_eq!(key(&mut a, KeyCode::F(10)), Command::Materials);
        a.busy = true;
        assert_eq!(key(&mut a, KeyCode::F(10)), Command::None);
        a.busy = false;
        a.switch(Mode::Chat);
        assert_eq!(key(&mut a, KeyCode::F(10)), Command::None);
        a.switch(Mode::Browse);
        a.panel = Panel::Materials(super::super::materials::Materials::new(
            crate::materials::Catalog {
                loaded_at: "synthetic".into(),
                entries: vec![],
                problem: None,
            },
        ));
        draw(&mut a, 90, 24);
        assert_eq!(key(&mut a, KeyCode::Esc), Command::CloseMaterials);
        assert_eq!(a.input.text, "Unsent 中文 draft");
    }
    #[test]
    fn recovery_entry_and_modal_preserve_chat_and_block_active_work() {
        let mut a = App::new(vec![]);
        a.input.insert("Unsent 中文 draft");
        assert_eq!(key(&mut a, KeyCode::F(11)), Command::Recovery);
        a.busy = true;
        assert_eq!(key(&mut a, KeyCode::F(11)), Command::None);
        a.busy = false;
        a.switch(Mode::Chat);
        assert_eq!(key(&mut a, KeyCode::F(11)), Command::None);
        a.switch(Mode::Browse);
        draw(&mut a, 110, 28);
        assert_eq!(a.action(Choice::Recovery), Command::Recovery);
        a.panel = Panel::Recovery(super::super::recovery::Recovery::default());
        draw(&mut a, 110, 28);
        assert_eq!(key(&mut a, KeyCode::F(2)), Command::None);
        assert_eq!(a.mode, Mode::Browse);
        assert_eq!(key(&mut a, KeyCode::Esc), Command::CloseRecovery);
        assert_eq!(a.input.text, "Unsent 中文 draft");
    }
    #[test]
    fn planning_entry_is_local_to_browse_and_respects_running_operations() {
        let mut a = App::new(vec![]);
        a.input.insert("Unfinished chat draft");
        assert_eq!(key(&mut a, KeyCode::F(5)), Command::Planning);
        draw(&mut a, 120, 30);
        assert_eq!(
            a.event(mouse(
                MouseEventKind::Down(MouseButton::Left),
                a.regions.planning
            )),
            Command::Planning
        );
        a.busy = true;
        assert_eq!(key(&mut a, KeyCode::F(5)), Command::None);
        assert_eq!(
            a.event(mouse(
                MouseEventKind::Down(MouseButton::Left),
                a.regions.planning
            )),
            Command::None
        );
        a.switch(Mode::Chat);
        assert_eq!(key(&mut a, KeyCode::F(5)), Command::None);
        assert_eq!(a.input.text, "Unfinished chat draft");
    }
    #[test]
    fn escape_consumes_reading_focus_before_cancellation_and_ctrl_c_only_clears() {
        let mut a = App::new(vec![]);
        a.switch(Mode::Chat);
        a.busy = true;
        a.input.insert("retained draft");
        a.append(&"\n\nHistory\n".repeat(60));
        draw(&mut a, 80, 24);
        a.event(mouse(MouseEventKind::ScrollUp, a.regions.transcript));
        assert_eq!(a.focus, Focus::Composer);
        assert!(!a.follow);
        assert_eq!(key(&mut a, KeyCode::Esc), Command::None);
        assert_eq!(a.focus, Focus::Composer);
        assert!(a.follow);
        assert_eq!(a.input.text, "retained draft");
        let repeat =
            KeyEvent::new_with_kind(KeyCode::Esc, KeyModifiers::NONE, KeyEventKind::Repeat);
        assert_eq!(a.event(Event::Key(repeat)), Command::None);
        assert_eq!(key(&mut a, KeyCode::Esc), Command::Cancel);
        assert_eq!(
            a.event(Event::Key(KeyEvent::new(
                KeyCode::Char('c'),
                KeyModifiers::CONTROL
            ))),
            Command::None
        );
        assert!(a.input.text.is_empty());
        assert!(a.busy);
    }
    #[test]
    fn input_is_ready_multiline_and_survives_mode_switching() {
        let mut a = App::new(vec![]);
        key(&mut a, KeyCode::F(2));
        key(&mut a, KeyCode::Char('中'));
        assert_eq!(a.event(Event::Paste("\n第二行".into())), Command::None);
        key(&mut a, KeyCode::F(2));
        key(&mut a, KeyCode::F(2));
        assert_eq!(
            key(&mut a, KeyCode::Enter),
            Command::Submit("中\n第二行".into())
        );
        assert_eq!(a.focus, Focus::Composer);
        a.busy = true;
        a.input.insert("next");
        assert_eq!(key(&mut a, KeyCode::Enter), Command::None);
        assert_eq!(a.input.text, "next");
    }
    #[test]
    fn list_focus_collapse_maximize_and_category_mouse() {
        let mut a = App::new(vec![]);
        draw(&mut a, 140, 40);
        key(&mut a, KeyCode::Enter);
        assert_eq!(a.focus, Focus::Content);
        key(&mut a, KeyCode::F(3));
        assert!(a.collapsed);
        key(&mut a, KeyCode::F(4));
        assert!(a.maximized);
        key(&mut a, KeyCode::Esc);
        assert!(!a.maximized && !a.collapsed);
        assert_eq!(a.focus, Focus::Documents);
        a.event(Event::Key(KeyEvent::new(
            KeyCode::Char('3'),
            KeyModifiers::ALT,
        )));
        assert_eq!(a.tab, 2);
        a.event(Event::Key(KeyEvent::new(
            KeyCode::Char('0'),
            KeyModifiers::ALT,
        )));
        assert_eq!(a.menu.as_ref().unwrap().rows.len(), 11);
        key(&mut a, KeyCode::Esc);
        draw(&mut a, 140, 40);
        let first = a.regions.categories[0].0;
        a.event(mouse(MouseEventKind::Down(MouseButton::Left), first));
        assert_eq!(a.tab, 0);
    }
    #[test]
    fn streaming_keeps_reading_position_and_scrollbar_drag_can_reach_bottom() {
        let mut a = App::new(vec![]);
        a.switch(Mode::Chat);
        a.append(&"History\n\n".repeat(40));
        let buffer = draw(&mut a, 70, 20);
        assert_eq!(
            buffer[(a.regions.bar.x, a.regions.bar.bottom() - 1)].symbol(),
            "█"
        );
        a.scroll_by(false, 5);
        let offset = a.transcript_scroll;
        a.append("\n\nnew reply");
        draw(&mut a, 70, 20);
        assert_eq!(a.transcript_scroll, offset);
        let bar = a.regions.bar;
        a.event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            Rect::new(bar.x, bar.bottom() - 1, 1, 1),
        ));
        assert_eq!(
            a.transcript_scroll,
            a.transcript.lines.len() - a.regions.transcript.height as usize
        );
        assert_eq!(a.focus, Focus::Composer);
        assert!(a.follow);
        key(&mut a, KeyCode::Esc);
        draw(&mut a, 70, 20);
        assert!(a.follow);
    }
    fn running_chat_with_history() -> App {
        let mut app = App::new(vec![]);
        app.switch(Mode::Chat);
        app.append(&"Earlier reply\n\n".repeat(60));
        app.input.insert("Unsent 中文 draft");
        app.input.cursor = 6;
        app.start_operation();
        draw(&mut app, 90, 24);
        app
    }
    fn approval_chat() -> App {
        let mut app = running_chat_with_history();
        app.busy = false;
        let session: Session=serde_json::from_value(serde_json::json!({"id":"approval-fixture","status":"waiting_approval","provider_fingerprint":"fixture","history":[],"pending":[{"id":"permission","name":"pm","arguments":"{\"command\":\"settings\",\"args\":[\"--document-language\",\"zh-TW\"]}"}],"questions":[],"last_output":"","error":null,"stage":"workflow"})).unwrap();
        app.finish_session(session);
        app
    }
    #[test]
    fn draft_review_restores_the_visible_diff_and_binds_the_apply_choice() {
        let mut app = approval_chat();
        let session: Session = serde_json::from_value(serde_json::json!({
            "id":"draft-fixture", "status":"waiting_draft_review", "provider_fingerprint":"fixture",
            "history":[], "pending":[{"id":"draft-call","name":"write_draft","arguments":"{}"}],
            "questions":[], "last_output":"", "error":null, "stage":"prd",
            "draft_preview":{"id":"preview-123","path":"PRD.md","packet_sha256":"packet","call_sha256":"call","baselines_sha256":"baseline",
                "text":"PRD.md\n\nProposed changes\n-    1  Before\n+    1  After\n\nCited evidence\n- Source.md\n\nOpen questions\nNone recorded."}
        })).unwrap();
        app.resume_chat(&session);
        let text = buffer_text(&draw(&mut app, 100, 38));
        for expected in [
            "Draft preview",
            "Proposed changes",
            "Before",
            "After",
            "Source.md",
            "Open questions",
            "Apply reviewed draft",
            "Discard and stop",
        ] {
            assert!(text.contains(expected), "Missing {expected}: {text}");
        }
        assert!(!text.contains("Always allow"));
        let Command::Approve(selection) = key(&mut app, KeyCode::Enter) else {
            panic!("Expected a draft review selection");
        };
        assert_eq!(selection.preview_id.as_deref(), Some("preview-123"));
        assert_eq!(selection.call.id, "draft-call");
        assert_eq!(selection.decision, crate::approval::Decision::Once);
        assert_eq!(app.input.text, "Unsent 中文 draft");
    }
    #[test]
    fn approval_composer_preserves_drafts_and_exposes_all_four_explicit_decisions() {
        use crate::approval::Decision;
        for (number, decision) in [
            ('1', Decision::Once),
            ('2', Decision::Conversation),
            ('3', Decision::Always),
            ('4', Decision::Deny),
        ] {
            let mut app = approval_chat();
            let image = paste_image(&mut app);
            let buffer = draw(&mut app, 100, 30);
            let text = buffer_text(&buffer);
            for expected in [
                "Tool approval",
                "Why:",
                "zh-TW",
                "Allow once",
                "Allow for this conversation",
                "Always allow (global settings)",
                "Deny and stop",
                "Enter confirm",
                "Esc deny",
            ] {
                assert!(text.contains(expected), "Missing {expected}: {text}");
            }
            assert_eq!(app.regions.composer.height, 0);
            assert_eq!(
                app.event(mouse(
                    MouseEventKind::Down(MouseButton::Left),
                    app.regions.status
                )),
                Command::None
            );
            assert!(app.menu.is_none());
            assert!(!text.contains("Unsent 中文 draft"));
            app.event(Event::Paste("Must not enter the preserved draft".into()));
            assert_eq!(ctrl(&mut app, 'c'), Command::None);
            assert_eq!(ctrl(&mut app, 'v'), Command::None);
            assert_eq!(key(&mut app, KeyCode::Char(number)), Command::None);
            let Command::Approve(selection) = key(&mut app, KeyCode::Enter) else {
                panic!("Expected an approval selection")
            };
            assert_eq!(selection.decision, decision);
            assert_eq!(selection.session_id, "approval-fixture");
            assert_eq!(selection.call.id, "permission");
            assert_eq!(app.input.text, "Unsent 中文 draft");
            assert_eq!(app.input.cursor, 6);
            assert_eq!(app.attachments[0].id, image);
        }
    }
    #[test]
    fn pending_approval_owns_decision_keys_while_the_file_pane_has_focus() {
        use crate::approval::Decision;

        for (decision_key, expected) in [
            (KeyCode::Esc, Decision::Deny),
            (KeyCode::Enter, Decision::Conversation),
        ] {
            let (_dir, workspace) = crate::session_contract::fixture();
            let mut app = approval_chat();
            let session = app.session.as_ref().unwrap().clone();
            app.approval = None;
            let image = paste_image(&mut app);
            for path in ["00_Governance/Settings.md", "00_Governance/Project.md"] {
                super::super::project_link::open(&workspace, &mut app, path, None).unwrap();
            }
            draw(&mut app, 100, 30);
            assert_eq!(app.focus, Focus::ProjectFile);
            app.update_approval(&session);
            draw(&mut app, 100, 30);

            app.event(Event::Key(KeyEvent::new(
                KeyCode::PageUp,
                KeyModifiers::CONTROL,
            )));
            let buffer = draw(&mut app, 100, 30);
            assert!(buffer_text(&buffer).contains("Settings.md"));
            assert!(app.approval.is_some());
            key(&mut app, KeyCode::Down);
            let Command::Approve(selection) = key(&mut app, decision_key) else {
                panic!("The approval picker must receive the decision before the file pane");
            };
            assert_eq!(selection.decision, expected);
            assert_eq!(app.input.text, "Unsent 中文 draft");
            assert_eq!(app.attachments[0].id, image);
            assert!(!app.project_files.area.is_empty());
            app.event(Event::Key(KeyEvent::new(
                KeyCode::PageDown,
                KeyModifiers::CONTROL,
            )));
            assert!(buffer_text(&draw(&mut app, 100, 30)).contains("Project.md"));
        }
    }

    #[test]
    fn approval_escape_overrides_scroll_mode_and_mouse_choices_use_the_pending_snapshot() {
        use crate::approval::Decision;
        let mut app = approval_chat();
        key(&mut app, KeyCode::PageUp);
        draw(&mut app, 100, 30);
        assert!(!app.follow);
        let Command::Approve(selection) = key(&mut app, KeyCode::Esc) else {
            panic!("Esc must deny the pending call")
        };
        assert_eq!(selection.decision, Decision::Deny);
        assert_eq!(app.input.text, "Unsent 中文 draft");
        let mut app = approval_chat();
        key(&mut app, KeyCode::F(2));
        assert_eq!(app.mode, Mode::Browse);
        key(&mut app, KeyCode::F(2));
        assert_eq!(app.mode, Mode::Chat);
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Down);
        let buffer = draw(&mut app, 100, 30);
        if let Some(path) = std::env::var_os("PM_TEST_APPROVAL_CAPTURE") {
            let capture = (0..buffer.area.height)
                .map(|y| buffer_row(&buffer, y).trim_end().to_owned())
                .collect::<Vec<_>>()
                .join("\n");
            std::fs::write(path, format!("SYNTHETIC TOOL APPROVAL\n{capture}\n")).unwrap();
        }
        let row = (0..buffer.area.height)
            .find(|y| buffer_row(&buffer, *y).contains("4. Deny and stop"))
            .unwrap();
        let area = app.approval.as_ref().unwrap().area;
        let command = app.event(mouse(
            MouseEventKind::Down(MouseButton::Left),
            Rect::new(area.x + 4, row, 1, 1),
        ));
        let Command::Approve(selection) = command else {
            panic!("Mouse choice must produce a decision")
        };
        assert_eq!(selection.decision, Decision::Deny);
        assert_eq!(selection.call.id, "permission");
    }
    #[test]
    fn approval_resume_and_small_terminals_keep_selection_available_without_editing_text() {
        let mut app = approval_chat();
        let saved = app.session.as_ref().unwrap().clone();
        app.reset_chat();
        app.resume_chat(&saved);
        assert!(app.approval.is_some());
        for (width, height) in [(1, 1), (2, 2), (15, 6), (30, 10), (90, 24)] {
            draw(&mut app, width, height);
            key(&mut app, KeyCode::Char('4'));
        }
        let Command::Approve(selection) = key(&mut app, KeyCode::Enter) else {
            panic!("Selection must remain usable")
        };
        assert_eq!(selection.decision, crate::approval::Decision::Deny);
        assert_eq!(app.input.text, "Unsent 中文 draft");
    }
    #[test]
    fn chat_follows_new_output_until_the_user_actually_scrolls_back() {
        let mut app = App::new(vec![]);
        app.switch(Mode::Chat);
        for content in ["", "Short reply"] {
            app.append(content);
            draw(&mut app, 90, 24);
            key(&mut app, KeyCode::PageUp);
            app.event(mouse(MouseEventKind::ScrollUp, app.regions.transcript));
            assert!(app.follow);
            assert_eq!(app.transcript_scroll, 0);
        }
        let mut app = running_chat_with_history();
        assert_eq!(app.transcript_scroll, app.transcript_max_scroll());
        for button in [MouseButton::Left, MouseButton::Right] {
            app.event(mouse(MouseEventKind::Down(button), app.regions.transcript));
            assert!(app.follow);
            assert!(app.menu.is_none());
        }
        key(&mut app, KeyCode::PageDown);
        app.event(mouse(MouseEventKind::ScrollDown, app.regions.transcript));
        assert!(app.follow);
        app.append("\n\nLatest streamed reply");
        let buffer = draw(&mut app, 90, 24);
        assert!(buffer_text(&buffer).contains("Latest streamed reply"));
        assert_eq!(app.transcript_scroll, app.transcript_max_scroll());
        assert_eq!(app.regions.back_to_bottom.height, 0);
    }
    #[test]
    fn page_up_and_mouse_wheel_show_a_centered_hint_and_escape_only_resumes_following() {
        for page_up in [true, false] {
            let mut app = running_chat_with_history();
            if page_up {
                assert_eq!(key(&mut app, KeyCode::PageUp), Command::None);
            } else {
                app.event(mouse(MouseEventKind::ScrollUp, app.regions.transcript));
            }
            assert!(!app.follow);
            let position = app.transcript_scroll;
            app.provider_event(crate::provider::Event::Text(
                "\n\nOutput while reading".into(),
            ));
            let buffer = draw(&mut app, 90, 24);
            assert_eq!(app.transcript_scroll, position);
            let hint = app.regions.back_to_bottom;
            assert_eq!(hint.height, 1);
            assert_eq!(hint.y, app.regions.transcript.bottom());
            assert_eq!(hint.bottom(), app.regions.composer.y - 1);
            let row = buffer_row(&buffer, hint.y);
            let caption = "Back to bottom · Esc";
            let left = row.find(caption).unwrap();
            let right = hint.width as usize - left - caption.width();
            assert!(left.abs_diff(right) <= 1, "{row:?}");
            assert!(!buffer_text(&buffer).contains("Esc cancel"));
            let scrolled = buffer.clone();
            assert_eq!(key(&mut app, KeyCode::Esc), Command::None);
            assert!(app.follow);
            assert!(app.busy);
            assert_eq!(app.focus, Focus::Composer);
            assert_eq!(app.input.text, "Unsent 中文 draft");
            assert_eq!(app.input.cursor, 6);
            let buffer = draw(&mut app, 90, 24);
            assert_eq!(app.transcript_scroll, app.transcript_max_scroll());
            assert!(!buffer_text(&buffer).contains("Back to bottom"));
            assert!(buffer_text(&buffer).contains("Output while reading"));
            assert!(buffer_text(&buffer).contains("Esc cancel"));
            if page_up && let Some(path) = std::env::var_os("PM_TEST_SCROLL_CAPTURE") {
                let capture = |buffer: &ratatui::buffer::Buffer| {
                    (0..buffer.area.height)
                        .map(|y| buffer_row(buffer, y).trim_end().to_owned())
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                std::fs::write(path, format!("SYNTHETIC CHAT — SCROLL MODE\n{}\n\nSYNTHETIC CHAT — FOLLOWING AFTER ESC\n{}\n", capture(&scrolled), capture(&buffer))).unwrap();
            }
            // The same physical key's repeat event must not cancel the active request.
            let repeat =
                KeyEvent::new_with_kind(KeyCode::Esc, KeyModifiers::NONE, KeyEventKind::Repeat);
            assert_eq!(app.event(Event::Key(repeat)), Command::None);
        }
    }
    #[test]
    fn scrolling_down_or_clicking_the_hint_resumes_following_without_escape() {
        for action in ["page", "wheel", "hint"] {
            let mut app = running_chat_with_history();
            key(&mut app, KeyCode::PageUp);
            draw(&mut app, 90, 24);
            for _ in 0..30 {
                if app.follow {
                    break;
                }
                match action {
                    "page" => {
                        key(&mut app, KeyCode::PageDown);
                    }
                    "wheel" => {
                        app.event(mouse(MouseEventKind::ScrollDown, app.regions.transcript));
                    }
                    _ => {
                        let hint = app.regions.back_to_bottom;
                        app.event(mouse(
                            MouseEventKind::Down(MouseButton::Left),
                            Rect::new(hint.x + hint.width / 2, hint.y, 1, 1),
                        ));
                    }
                }
                draw(&mut app, 90, 24);
            }
            assert!(app.follow, "{action} did not resume following");
            assert!(app.busy);
            assert_eq!(app.focus, Focus::Composer);
            app.append("\n\nContinued after reaching bottom");
            let buffer = draw(&mut app, 90, 24);
            assert!(buffer_text(&buffer).contains("Continued after reaching bottom"));
            assert!(!buffer_text(&buffer).contains("Back to bottom"));
            assert_eq!(app.transcript_scroll, app.transcript_max_scroll());
        }
    }
    #[test]
    fn escape_in_scroll_mode_closes_suggestions_and_returns_to_bottom_without_cancel() {
        let mut app = running_chat_with_history();
        key(&mut app, KeyCode::PageUp);
        draw(&mut app, 90, 24);
        app.input.clear();
        app.event(Event::Paste("/sta".into()));
        assert!(app.completion.is_some());
        assert_eq!(key(&mut app, KeyCode::Esc), Command::None);
        assert!(app.follow);
        assert!(app.busy);
        assert!(app.completion.is_none());
        assert_eq!(app.input.text, "/sta");
        assert_eq!(key(&mut app, KeyCode::Esc), Command::Cancel);
    }
    #[test]
    fn scroll_hint_handles_small_windows_and_disappears_when_history_fits() {
        let mut app = running_chat_with_history();
        key(&mut app, KeyCode::PageUp);
        let position = app.transcript_scroll;
        for (width, height) in [(90, 24), (30, 8), (1, 1), (2, 2), (15, 6), (90, 24)] {
            draw(&mut app, width, height);
            assert!(!app.follow);
            assert!(app.regions.back_to_bottom.height <= 1);
            assert_eq!(app.transcript_scroll, position);
        }
        draw(&mut app, 140, 300);
        assert!(app.follow);
        assert_eq!(app.transcript_scroll, 0);
        assert_eq!(app.regions.back_to_bottom.height, 0);
    }
    #[test]
    fn chat_is_borderless_and_input_has_gray_background() {
        let mut a = App::new(vec![]);
        a.switch(Mode::Chat);
        a.append("**Rendered**");
        let buffer = draw(&mut a, 90, 24);
        assert_eq!(
            buffer[(a.regions.composer.x, a.regions.composer.y)].bg,
            Color::DarkGray
        );
        let text = buffer
            .content
            .iter()
            .map(|c| c.symbol())
            .collect::<String>();
        assert!(!text.contains("**"));
        assert!(!text.contains('┌'));
        for (w, h) in [(1, 1), (2, 2), (30, 8), (80, 24), (140, 40)] {
            draw(&mut a, w, h);
        }
    }
    #[test]
    fn missing_usage_is_unknown_and_menu_escape_never_cancels() {
        let mut a = App::new(vec![]);
        a.switch(Mode::Chat);
        a.busy = true;
        assert!(a.usage_text().contains("not provided"));
        assert!(!a.usage_text().contains("0%"));
        a.usage = Some(Usage {
            input_tokens: Some(0),
            ..Usage::default()
        });
        assert!(a.usage_text().contains("input: 0"));
        assert!(a.usage_text().contains("output: not provided"));
        key(&mut a, KeyCode::F(1));
        assert_eq!(key(&mut a, KeyCode::Esc), Command::None);
        assert!(a.menu.is_none());
    }
}

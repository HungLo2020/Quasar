//! The program without its window: state, commands and interface.
use crate::covers;
use quasar_jobs::{JobError, JobHandle, JobPool, JobPoolConfig};
use quasar_pictures::{PictureConfig, PictureLoader};
use quasar_ui::{
    ActionId, Color, Edges, Layer, LayoutItem, Length, NodeId, NodeStyle, PanelLayout, Picture,
    Rect, StackDirection, TextMeasure, TextStyle, Theme, Ui, UiEvent, UiInput, UiResult, UiText,
    Vec2, Widget,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub const COUNT: usize = 1000;
/// The most that loaded covers may take.
pub const MEMORY: usize = 32 << 20;
/// How often a job may wake the window.
const TELL: Duration = Duration::from_millis(100);
const MAKE: ActionId = ActionId::new(1);
const CANCEL: ActionId = ActionId::new(2);

enum Work {
    Make(JobHandle<()>),
    Find(JobHandle<Vec<PathBuf>>),
}

/// The nodes that change while a job runs.
struct Nodes {
    make: NodeId,
    cancel: NodeId,
    bar: NodeId,
    status: NodeId,
    shelf: NodeId,
}

pub struct App {
    folder: PathBuf,
    pub covers: Vec<PathBuf>,
    pub pictures: PictureLoader,
    pool: JobPool,
    work: Option<Work>,
    /// How the last job ended, or how the one under way is getting on.
    pub status: String,
    wake: Arc<dyn Fn() + Send + Sync>,
    ui: Ui,
    nodes: Option<Nodes>,
}

impl App {
    /// `workers` run the jobs and load the pictures. With 0 nothing happens
    /// outside [`Self::finish`], which suits tests.
    pub fn new(folder: impl Into<PathBuf>, workers: usize) -> Result<Self, JobError> {
        let pictures = PictureLoader::new(PictureConfig {
            workers,
            memory: MEMORY,
            ..Default::default()
        })?;
        let mut app = Self {
            folder: folder.into(),
            covers: Vec::new(),
            pictures,
            pool: JobPool::new(JobPoolConfig::new(workers.min(1), 4))?,
            work: None,
            status: String::new(),
            wake: Arc::new(|| {}),
            ui: Ui::new(Theme::modern()),
            nodes: None,
        };
        app.act("find");
        Ok(app)
    }

    pub fn ui(&self) -> &Ui {
        &self.ui
    }
    pub fn ui_mut(&mut self) -> &mut Ui {
        &mut self.ui
    }
    pub fn shelf(&self) -> Option<NodeId> {
        self.nodes.as_ref().map(|nodes| nodes.shelf)
    }
    /// Whether a job is under way.
    pub fn is_busy(&self) -> bool {
        self.work.is_some()
    }

    /// Lets jobs and pictures wake the window that shows this.
    pub fn set_wake(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        self.wake = Arc::new(wake);
        let wake = self.wake.clone();
        self.pictures.on_ready(move || wake());
        match &self.work {
            Some(Work::Make(job)) => self.watch(job),
            Some(Work::Find(job)) => self.watch(job),
            None => {}
        }
    }

    fn watch<T>(&self, job: &JobHandle<T>) {
        let wake = self.wake.clone();
        job.on_update(TELL, move |_| wake());
    }

    /// Does one command, as a button or a script line would. Returns whether
    /// there is such a command.
    pub fn act(&mut self, command: &str) -> bool {
        let (name, rest) = command.split_once(' ').unwrap_or((command, ""));
        let folder = self.folder.clone();
        match name {
            "cancel" => match &self.work {
                Some(Work::Make(job)) => job.cancel(),
                Some(Work::Find(job)) => job.cancel(),
                None => {}
            },
            // One job at a time.
            "make" | "find" if self.work.is_some() => {}
            "make" => {
                let count = rest.trim().parse().unwrap_or(COUNT);
                let job = self
                    .pool
                    .spawn(move |context| covers::make(context, &folder, count));
                self.begin(job, Work::Make);
            }
            "find" => {
                let job = self
                    .pool
                    .spawn(move |context| covers::find(context, &folder));
                self.begin(job, Work::Find);
            }
            _ => return false,
        }
        true
    }

    fn begin<T>(&mut self, job: Result<JobHandle<T>, JobError>, work: fn(JobHandle<T>) -> Work) {
        match job {
            Ok(job) => {
                self.watch(&job);
                self.work = Some(work(job));
            }
            Err(error) => self.status = covers::explain(&error),
        }
    }

    /// Takes the result of a job that has ended. Returns whether the shelf
    /// must be built again.
    fn take_result(&mut self) -> bool {
        match &self.work {
            Some(Work::Make(job)) => match job.try_take() {
                None => false,
                Some(result) => {
                    self.work = None;
                    match result {
                        Ok(()) => {
                            // Other pictures are in the files now.
                            self.pictures.clear();
                            self.act("find");
                        }
                        Err(error) => self.status = covers::explain(&error),
                    }
                    false
                }
            },
            Some(Work::Find(job)) => match job.try_take() {
                None => false,
                Some(Ok(covers)) => {
                    self.work = None;
                    self.covers = covers;
                    self.status = match self.covers.len() {
                        0 => "No covers yet. Make some!".into(),
                        count => format!("{count} covers"),
                    };
                    true
                }
                Some(Err(error)) => {
                    self.work = None;
                    self.status = covers::explain(&error);
                    false
                }
            },
            None => false,
        }
    }

    /// Runs the jobs and loads the pictures on this thread, when there are no
    /// workers.
    pub fn finish(&mut self) {
        while self.work.is_some() {
            self.pool.run_all();
            self.take_result();
        }
        self.nodes = None;
        self.pictures.run();
    }

    /// Stops the job under way and waits for it, so that it is never cut off
    /// in an uncancellable stretch.
    pub fn close(&mut self) {
        self.act("cancel");
        let _ = self.pool.shutdown();
    }

    /// One frame: takes the input, brings the interface up to date and asks
    /// for the pictures in view.
    pub fn update(
        &mut self,
        input: &UiInput,
        viewport: Rect,
        scale: f32,
        measure: &dyn TextMeasure,
        seconds: f32,
    ) {
        if self.take_result() || self.nodes.is_none() {
            let built = self.build();
            debug_assert!(built.is_ok(), "{built:?}");
        }
        let shown = self.show_progress();
        debug_assert!(shown.is_ok(), "{shown:?}");
        let frame = self
            .ui
            .update(input, viewport, scale, Edges::ZERO, measure, seconds);
        for event in &frame.events {
            // A job that begins asks for another frame, which shows it.
            match event {
                UiEvent::Pressed(MAKE) => self.act("make"),
                UiEvent::Pressed(CANCEL) => self.act("cancel"),
                _ => false,
            };
        }
        self.ui.load_pictures(&mut self.pictures);
    }

    /// The bar, the words beside it and the cancel button.
    fn show_progress(&mut self) -> UiResult<()> {
        let Some(nodes) = &self.nodes else {
            return Ok(());
        };
        let (progress, can_cancel) = match &self.work {
            Some(Work::Make(job)) => (job.progress(), job.can_cancel()),
            Some(Work::Find(job)) => (job.progress(), job.can_cancel()),
            None => (None, false),
        };
        let busy = self.work.is_some();
        self.ui.set_visible(nodes.bar, busy)?;
        self.ui.set_visible(nodes.cancel, busy)?;
        self.ui.set_enabled(nodes.cancel, can_cancel)?;
        self.ui.set_enabled(nodes.make, !busy)?;
        if let Some(progress) = &progress {
            self.ui.set_progress(nodes.bar, progress.fraction())?;
            self.status = match progress.total {
                Some(total) => format!("{}: {} of {total}", progress.message, progress.done),
                None => format!("{}…", progress.message),
            };
        }
        self.ui
            .set_text(nodes.status, UiText::literal(self.status.clone()))
    }

    fn build(&mut self) -> UiResult<()> {
        let theme = Theme::modern();
        let mut ui = Ui::new(theme.clone());
        let page = ui.add_root(
            stack(StackDirection::Vertical, 0.0, 0.0),
            LayoutItem::fill(),
            Layer::Normal,
            false,
        );
        ui.set_style(page, Some(NodeStyle::filled(theme.background)))?;
        let tools = ui.add_child(
            page,
            stack(StackDirection::Horizontal, 10.0, 8.0),
            LayoutItem::size(Length::Fill, Length::fixed(48.0)),
        )?;
        ui.set_style(tools, Some(NodeStyle::filled(theme.panel)))?;
        let button = |ui: &mut Ui, text: String, action| {
            let button = Widget::Button {
                text: UiText::literal(text),
                action: Some(action),
            };
            ui.add_child(tools, button, LayoutItem::auto())
        };
        let make = button(&mut ui, format!("Make {COUNT} covers"), MAKE)?;
        let cancel = button(&mut ui, "Cancel".into(), CANCEL)?;
        let bar = Widget::Progress {
            label: UiText::literal(""),
            value: 0.0,
            max: 0.0,
        };
        let bar = ui.add_child(
            tools,
            bar,
            LayoutItem::size(Length::fixed(220.0), Length::fixed(14.0))
                .with_margin(Edges::new(0.0, 9.0, 0.0, 0.0)),
        )?;
        ui.set_access_name(bar, Some("Progress".into()))?;
        let status = Widget::shortened_label(UiText::literal(""), TextStyle::Dim, 1);
        let status = ui.add_child(
            tools,
            status,
            LayoutItem::size(Length::Fill, Length::Auto)
                .with_margin(Edges::new(0.0, 8.0, 0.0, 0.0)),
        )?;

        let shelf = Widget::Panel {
            layout: PanelLayout::AutoGrid {
                min_width: 130.0,
                gap: 14.0,
            },
            padding: Edges::all(14.0),
            clip: true,
            scrollable: true,
        };
        let shelf = ui.add_child(page, shelf, LayoutItem::fill())?;
        ui.set_key(shelf, Some("shelf".into()))?;
        ui.set_style(shelf, Some(NodeStyle::transparent()))?;
        for cover in &self.covers {
            let name = cover.file_stem().unwrap_or_default().to_string_lossy();
            let card = ui.add_child(
                shelf,
                stack(StackDirection::Vertical, 4.0, 0.0),
                LayoutItem::size(Length::Fill, Length::fixed(214.0)),
            )?;
            ui.set_style(card, Some(NodeStyle::transparent()))?;
            let image = Widget::Image {
                image: 0,
                source: None,
                size: Vec2::new(130.0, 190.0),
                tint: Color::WHITE,
            };
            let wide = LayoutItem::size(Length::Fill, Length::fixed(190.0));
            let image = ui.add_child(card, image, wide)?;
            let picture = Picture::new(cover.to_string_lossy()).cover();
            ui.set_picture(image, Some(picture))?;
            ui.set_access_name(image, Some(format!("Cover {name}")))?;
            let title = Widget::label(UiText::literal(name), TextStyle::Small);
            let title = ui.add_child(card, title, LayoutItem::auto())?;
            ui.set_text_color(title, Some(Color::rgb(170, 176, 190)))?;
        }
        ui.carry_from(&self.ui);
        self.ui = ui;
        self.nodes = Some(Nodes {
            make,
            cancel,
            bar,
            status,
            shelf,
        });
        Ok(())
    }
}

fn stack(direction: StackDirection, gap: f32, padding: f32) -> Widget {
    Widget::Panel {
        layout: PanelLayout::Stack { direction, gap },
        padding: Edges::all(padding),
        clip: false,
        scrollable: false,
    }
}

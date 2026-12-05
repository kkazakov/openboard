//! The application window: Adwaita navigation split with the project sidebar and the selected
//! section, a trailing task inspector, sync state in the header and a non-modal banner, and the
//! background poll that reloads after external writes and pulls.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use adw::prelude::*;
use gtk::prelude::*;
use gtk::{gio, glib};
use libadwaita as adw;

use openboard_core::{Project, ProjectStore, SyncState, TaskItem, TaskStatus};

use crate::config::Config;
use crate::{board, dialogs, task_panel};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Overview,
    Board,
    Modules,
    Labels,
}

impl Section {
    pub fn title(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Board => "Board",
            Self::Modules => "Modules",
            Self::Labels => "Labels",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Overview => "view-grid-symbolic",
            Self::Board => "view-columns-symbolic",
            Self::Modules => "view-list-bullet-symbolic",
            Self::Labels => "tag-symbolic",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::Board => "board",
            Self::Modules => "modules",
            Self::Labels => "labels",
        }
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Rc<Window>>> = const { RefCell::new(None) };
}

/// The window the application actions operate on (the newest one).
pub fn register(window: &Rc<Window>) {
    CURRENT.with(|current| *current.borrow_mut() = Some(window.clone()));
}

pub fn with_current(action: impl FnOnce(&Rc<Window>)) {
    CURRENT.with(|current| {
        if let Some(window) = current.borrow().clone() {
            action(&window);
        }
    });
}

#[derive(Clone)]
enum SidebarTarget {
    Project(String),
    Section(Section),
}

pub struct Window {
    pub app: adw::Application,
    pub store: Arc<ProjectStore>,
    pub config: RefCell<Config>,
    pub window: adw::ApplicationWindow,
    pub sidebar: gtk::ListBox,
    sidebar_targets: RefCell<Vec<SidebarTarget>>,
    pub content_stack: gtk::Stack,
    pub inspector_host: gtk::Box,
    pub banner: adw::Banner,
    pub sync_button: gtk::MenuButton,
    pub sync_label: gtk::Label,
    pub title: adw::WindowTitle,
    pub project: RefCell<Option<String>>,
    pub section: Cell<Section>,
    pub task: RefCell<Option<String>>,
    pub task_rows: RefCell<Vec<(String, gtk::Widget)>>,
    pub filter_module: RefCell<Option<String>>,
    pub filter_label: RefCell<Option<String>>,
    pub list_mode: Cell<bool>,
    pub stop: Arc<AtomicBool>,
    pub notes_dirty: Cell<bool>,
    pub notes_generation: Cell<u64>,
    pub notes_view: RefCell<Option<gtk::TextView>>,
    pub preview_button: RefCell<Option<gtk::ToggleButton>>,
    pub inspector_stack: RefCell<Option<gtk::Stack>>,
    data_rx: RefCell<Option<Receiver<()>>>,
    pub dragging: Cell<bool>,
}

impl Window {
    pub fn open(
        app: &adw::Application,
        store: Arc<ProjectStore>,
        config: Config,
        parent: Option<&adw::ApplicationWindow>,
    ) -> Rc<Self> {
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("OpenBoard")
            .default_width(1440)
            .default_height(900)
            .build();
        window.set_size_request(900, 600);

        let nav = adw::NavigationSplitView::new();
        nav.set_min_sidebar_width(220.0);
        nav.set_max_sidebar_width(300.0);
        nav.set_sidebar_width_fraction(0.17);

        let sidebar = gtk::ListBox::new();
        sidebar.add_css_class("navigation-sidebar");
        sidebar.set_selection_mode(gtk::SelectionMode::Single);

        let sidebar_scroller = gtk::ScrolledWindow::new();
        sidebar_scroller.set_child(Some(&sidebar));
        sidebar_scroller.set_vexpand(true);
        sidebar_scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);

        let new_project = gtk::Button::with_label("New Project");
        new_project.add_css_class("pill");
        new_project.add_css_class("suggested-action");
        new_project.set_margin_top(8);
        new_project.set_margin_bottom(12);
        new_project.set_margin_start(12);
        new_project.set_margin_end(12);

        let sidebar_content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        sidebar_content.append(&sidebar_scroller);
        sidebar_content.append(&new_project);

        let sidebar_header = adw::HeaderBar::new();
        let sidebar_title = adw::WindowTitle::new("OpenBoard", "Projects");
        sidebar_header.set_title_widget(Some(&sidebar_title));
        let menu = gtk::MenuButton::new();
        menu.set_icon_name("open-menu-symbolic");
        menu.set_tooltip_text(Some("Main menu"));
        menu.set_menu_model(Some(&app_menu()));
        sidebar_header.pack_end(&menu);

        let sidebar_toolbar = adw::ToolbarView::new();
        sidebar_toolbar.add_top_bar(&sidebar_header);
        sidebar_toolbar.set_content(Some(&sidebar_content));
        let sidebar_page = adw::NavigationPage::new(&sidebar_toolbar, "Projects");
        nav.set_sidebar(Some(&sidebar_page));

        let title = adw::WindowTitle::new("OpenBoard", "");
        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&title));

        let search = gtk::Button::from_icon_name("system-search-symbolic");
        search.set_tooltip_text(Some("Search (Ctrl+K)"));
        header.pack_start(&search);
        let new_task = gtk::Button::from_icon_name("list-add-symbolic");
        new_task.set_tooltip_text(Some("New task (Ctrl+N)"));
        header.pack_start(&new_task);

        let sync_label = gtk::Label::new(Some("Local"));
        sync_label.add_css_class("caption");
        let sync_icon = gtk::Image::from_icon_name("emblem-ok-symbolic");
        let sync_child = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        sync_child.append(&sync_icon);
        sync_child.append(&sync_label);
        let sync_button = gtk::MenuButton::new();
        sync_button.set_child(Some(&sync_child));
        sync_button.set_tooltip_text(Some("Sync state and actions"));
        sync_button.set_popover(Some(&sync_popover()));
        header.pack_end(&sync_button);

        let banner = adw::Banner::new("");
        banner.set_revealed(false);

        let content_stack = gtk::Stack::new();
        content_stack.set_transition_type(gtk::StackTransitionType::Crossfade);
        content_stack.set_transition_duration(120);
        content_stack.set_vexpand(true);
        content_stack.set_hexpand(true);

        let inspector_host = gtk::Box::new(gtk::Orientation::Vertical, 0);
        inspector_host.set_size_request(340, -1);
        inspector_host.set_hexpand(false);
        inspector_host.set_vexpand(true);
        inspector_host.set_visible(false);
        inspector_host.add_css_class("inspector-pane");

        // A real horizontal reflow, not an overlay: opening the inspector narrows the board so the
        // selected lane stays visible. Below the threshold the window becomes too narrow to use, so
        // the app keeps its 900×600 minimum and the board scrolls horizontally instead.
        let body = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        body.set_vexpand(true);
        body.set_hexpand(true);
        body.append(&content_stack);
        body.append(&inspector_host);

        let main_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        main_box.append(&banner);
        main_box.append(&body);

        let main_toolbar = adw::ToolbarView::new();
        main_toolbar.add_top_bar(&header);
        main_toolbar.set_content(Some(&main_box));
        let main_page = adw::NavigationPage::new(&main_toolbar, "Board");
        nav.set_content(Some(&main_page));

        window.set_content(Some(&nav));

        let this = Rc::new(Self {
            app: app.clone(),
            store,
            config: RefCell::new(config),
            window,
            sidebar,
            sidebar_targets: RefCell::new(Vec::new()),
            content_stack,
            inspector_host,
            banner,
            sync_button,
            sync_label,
            title,
            project: RefCell::new(None),
            section: Cell::new(Section::Overview),
            task: RefCell::new(None),
            task_rows: RefCell::new(Vec::new()),
            filter_module: RefCell::new(None),
            filter_label: RefCell::new(None),
            list_mode: Cell::new(false),
            stop: Arc::new(AtomicBool::new(false)),
            notes_dirty: Cell::new(false),
            notes_generation: Cell::new(0),
            notes_view: RefCell::new(None),
            preview_button: RefCell::new(None),
            inspector_stack: RefCell::new(None),
            data_rx: RefCell::new(None),
            dragging: Cell::new(false),
        });

        register(&this);
        this.install_actions();
        this.connect_sidebar();
        this.connect_header(&search, &new_task, &new_project);
        this.start_sync_ui();
        this.start_poll();
        this.connect_close();
        this.refresh();
        if let Some(parent) = parent {
            this.window.set_transient_for(Some(parent));
        }
        this.window.present();
        this
    }

    pub fn project(&self) -> Option<Project> {
        let id = self.project.borrow().clone()?;
        self.store
            .projects(true)
            .ok()?
            .into_iter()
            .find(|project| project.id == id)
    }

    pub fn projects(&self) -> Vec<Project> {
        self.store.projects(false).unwrap_or_default()
    }

    pub fn visible_tasks(&self, project: &Project) -> Vec<TaskItem> {
        let module = self.filter_module.borrow().clone();
        let label = self.filter_label.borrow().clone();
        self.store
            .tasks(project.id.clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|task| {
                module
                    .as_ref()
                    .is_none_or(|id| task.module_id.as_ref() == Some(id))
            })
            .filter(|task| label.as_ref().is_none_or(|id| task.label_ids.contains(id)))
            .collect()
    }

    pub fn lanes(&self, project: &Project) -> Vec<openboard_core::Lane> {
        self.store.lanes(project.id.clone()).unwrap_or_default()
    }

    pub fn labels(&self, project: &Project) -> Vec<openboard_core::TaskLabel> {
        self.store.labels(project.id.clone()).unwrap_or_default()
    }

    pub fn modules(&self, project: &Project) -> Vec<openboard_core::Module> {
        self.store.modules(project.id.clone()).unwrap_or_default()
    }

    pub fn select_project(self: &Rc<Self>, id: String) {
        self.save_notes_now();
        *self.project.borrow_mut() = Some(id);
        self.section.set(Section::Overview);
        *self.task.borrow_mut() = None;
        *self.filter_module.borrow_mut() = None;
        *self.filter_label.borrow_mut() = None;
        self.inspector_host.set_visible(false);
        self.refresh();
    }

    pub fn set_section(self: &Rc<Self>, section: Section) {
        self.save_notes_now();
        self.section.set(section);
        *self.task.borrow_mut() = None;
        self.inspector_host.set_visible(false);
        self.refresh();
    }

    pub fn open_task(self: &Rc<Self>, id: String) {
        if self.task.borrow().as_deref() != Some(&id) {
            self.save_notes_now();
        }
        *self.task.borrow_mut() = Some(id);
        self.sync_task_selection();
        task_panel::build(self);
        self.inspector_host.set_visible(true);
    }

    pub fn close_inspector(self: &Rc<Self>) {
        self.save_notes_now();
        *self.task.borrow_mut() = None;
        self.sync_task_selection();
        self.notes_view.borrow_mut().take();
        self.inspector_host.set_visible(false);
    }

    pub fn sync_task_selection(&self) {
        let selected = self.task.borrow().clone();
        for (id, widget) in self.task_rows.borrow().iter() {
            let active = selected.as_deref() == Some(id.as_str());
            let class = if widget.has_css_class("task-card") {
                "selected-card"
            } else {
                "selected-row"
            };
            if active {
                widget.add_css_class(class);
            } else {
                widget.remove_css_class(class);
            }
        }
    }

    pub fn refresh(self: &Rc<Self>) {
        self.refresh_sidebar();
        self.refresh_content();
        self.refresh_sync();
        if !self.notes_dirty.get() && self.task.borrow().is_some() {
            task_panel::build(self);
        }
    }

    pub(crate) fn refresh_sidebar(self: &Rc<Self>) {
        while let Some(child) = self.sidebar.first_child() {
            self.sidebar.remove(&child);
        }
        self.sidebar_targets.borrow_mut().clear();
        let projects = self.projects();
        if self
            .project
            .borrow()
            .as_ref()
            .is_none_or(|id| !projects.iter().any(|p| &p.id == id))
        {
            *self.project.borrow_mut() = projects.first().map(|p| p.id.clone());
        }
        let selected = self.project.borrow().clone();
        for project in &projects {
            let row = project_row(project, selected.as_deref() == Some(project.id.as_str()));
            self.sidebar.append(&row);
            self.sidebar_targets
                .borrow_mut()
                .push(SidebarTarget::Project(project.id.clone()));
        }
        if self.project().is_some() {
            for section in [
                Section::Overview,
                Section::Board,
                Section::Modules,
                Section::Labels,
            ] {
                let row = section_row(section, self.section.get() == section);
                self.sidebar.append(&row);
                self.sidebar_targets
                    .borrow_mut()
                    .push(SidebarTarget::Section(section));
            }
        }
    }

    fn connect_sidebar(self: &Rc<Self>) {
        let this = self.clone();
        self.sidebar.connect_row_activated(move |_, row| {
            let index = row.index() as usize;
            let target = this.sidebar_targets.borrow().get(index).cloned();
            if let Some(target) = target {
                match target {
                    SidebarTarget::Project(id) => this.select_project(id),
                    SidebarTarget::Section(section) => this.set_section(section),
                }
            }
        });
    }

    fn connect_header(
        self: &Rc<Self>,
        search: &gtk::Button,
        new_task: &gtk::Button,
        new_project: &gtk::Button,
    ) {
        let this = self.clone();
        search.connect_clicked(move |_| dialogs::search(&this));
        let this = self.clone();
        new_task.connect_clicked(move |_| dialogs::new_task(&this, None));
        let this = self.clone();
        new_project.connect_clicked(move |_| dialogs::new_project(&this));
        // The main menu popover is built from actions; Settings lives there.
    }

    fn install_actions(self: &Rc<Self>) {
        let this = self.clone();
        self.window
            .add_action_entries([gio_action("search", move || dialogs::search(&this))]);
        let this = self.clone();
        self.window
            .add_action_entries([gio_action("new-task", move || {
                dialogs::new_task(&this, None)
            })]);
        let this = self.clone();
        self.window
            .add_action_entries([gio_action("new-project", move || {
                dialogs::new_project(&this)
            })]);
        let this = self.clone();
        self.window
            .add_action_entries([gio_action("settings", move || dialogs::settings(&this))]);
        let this = self.clone();
        self.window
            .add_action_entries([gio_action("quit", move || this.window.close())]);
        let this = self.clone();
        self.window
            .add_action_entries([gio_action("sync-now", move || this.sync_in_background())]);
        let this = self.clone();
        self.window
            .add_action_entries([gio_action("commit-now", move || {
                if let Err(error) = this.store.commit_now() {
                    this.show_error(&error.to_string());
                }
                this.refresh_sync();
            })]);
        let this = self.clone();
        self.window
            .add_action_entries([gio_action("import", move || dialogs::import_json(&this))]);
        let this = self.clone();
        self.window
            .add_action_entries([gio_action("export", move || dialogs::export_json(&this))]);
        let app = self.app.clone();
        app.set_accels_for_action("win.search", &["<Control>k"]);
        app.set_accels_for_action("win.new-task", &["<Control>n"]);
        app.set_accels_for_action("win.new-project", &["<Control><Shift>n"]);
        app.set_accels_for_action("win.settings", &["<Control>comma"]);
        app.set_accels_for_action("win.quit", &["<Control>q"]);
    }

    fn start_sync_ui(self: &Rc<Self>) {
        let this = self.clone();
        glib::timeout_add_seconds_local(1, move || {
            this.refresh_sync();
            glib::ControlFlow::Continue
        });
    }

    pub(crate) fn refresh_sync(&self) {
        let status = self.store.sync_status();
        let (text, icon) = match status.state {
            SyncState::Local => ("Local only", "network-offline-symbolic"),
            SyncState::Syncing => ("Syncing…", "emblem-synchronizing-symbolic"),
            SyncState::Synced => ("Synced", "emblem-ok-symbolic"),
            SyncState::Pending => ("Pending", "document-save-symbolic"),
            SyncState::Offline => ("Offline", "network-error-symbolic"),
            SyncState::Error => ("Error", "dialog-error-symbolic"),
        };
        self.sync_label.set_text(text);
        if let Some(child) = self
            .sync_button
            .child()
            .and_then(|child| child.downcast::<gtk::Box>().ok())
            && let Some(image) = child
                .first_child()
                .and_then(|image| image.downcast::<gtk::Image>().ok())
        {
            image.set_icon_name(Some(icon));
        }
        let tooltip = if status.message.is_empty() {
            status.remote.clone()
        } else {
            status.message.clone()
        };
        self.sync_button.set_tooltip_text(Some(&tooltip));
        let problem = matches!(status.state, SyncState::Offline | SyncState::Error);
        if problem {
            let repo = self.store.repo_path();
            let message = if status.message.is_empty() {
                format!("Could not sync {repo}")
            } else {
                format!("{} · {repo}", status.message)
            };
            self.banner.set_title(&message);
            self.banner.set_button_label(Some("Retry"));
            self.banner.set_revealed(true);
        } else {
            self.banner.set_revealed(false);
        }
        // The window subtitle carries the project and section, not sync.
    }

    fn start_poll(self: &Rc<Self>) {
        let (tx, rx) = channel();
        *self.data_rx.borrow_mut() = Some(rx);
        let store = self.store.clone();
        let stop = self.stop.clone();
        std::thread::spawn(move || {
            let mut seen = store.data_version().unwrap_or(0);
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_secs(1));
                if let Ok(version) = store.data_version()
                    && version != seen
                {
                    seen = version;
                    if tx.send(()).is_err() {
                        return;
                    }
                }
            }
        });
        let this = self.clone();
        glib::timeout_add_local(Duration::from_millis(300), move || {
            let mut changed = false;
            if let Some(rx) = this.data_rx.borrow().as_ref() {
                while rx.try_recv().is_ok() {
                    changed = true;
                }
            }
            if changed && !this.dragging.get() && !this.notes_dirty.get() {
                this.refresh();
            }
            glib::ControlFlow::Continue
        });
    }

    fn connect_close(self: &Rc<Self>) {
        let this = self.clone();
        self.window.connect_close_request(move |_| {
            this.save_notes_now();
            this.stop.store(true, Ordering::Relaxed);
            let _ = this.store.shutdown();
            glib::Propagation::Proceed
        });
    }

    pub fn sync_in_background(self: &Rc<Self>) {
        let store = self.store.clone();
        std::thread::spawn(move || {
            let _ = store.sync_now();
        });
    }

    pub fn save_notes_now(self: &Rc<Self>) {
        if !self.notes_dirty.get() {
            return;
        }
        let Some(_task_id) = self.task.borrow().clone() else {
            return;
        };
        let Some(view) = self.notes_view.borrow().clone() else {
            return;
        };
        let buffer = view.buffer();
        let notes = buffer
            .text(&buffer.start_iter(), &buffer.end_iter(), false)
            .to_string();
        if let Some(mut task) = self.current_task() {
            if task.notes != notes {
                task.notes = notes;
                match self.store.update_task(task) {
                    Ok(_) => {
                        self.notes_dirty.set(false);
                    }
                    Err(error) => self.show_error(&error.to_string()),
                }
            } else {
                self.notes_dirty.set(false);
            }
        }
    }

    pub fn current_task(&self) -> Option<TaskItem> {
        let id = self.task.borrow().clone()?;
        let project = self.project()?;
        self.store
            .tasks(project.id.clone())
            .ok()?
            .into_iter()
            .chain(self.store.archived_tasks(project.id).ok()?)
            .find(|task| task.id == id)
    }

    pub fn show_error(self: &Rc<Self>, message: &str) {
        let dialog = adw::AlertDialog::new(Some("Something needs attention"), Some(message));
        dialog.add_response("close", "Close");
        dialog.present(Some(&self.window));
    }

    pub fn set_list_mode(self: &Rc<Self>, list: bool) {
        self.list_mode.set(list);
        self.refresh_content();
    }

    pub fn select_project_named(self: &Rc<Self>, key: &str) {
        let projects = self.projects();
        if let Some(project) = projects.iter().find(|project| {
            project.id == key
                || project.key.eq_ignore_ascii_case(key)
                || project.name.eq_ignore_ascii_case(key)
        }) {
            self.select_project(project.id.clone());
        }
    }

    pub fn open_task_id(self: &Rc<Self>, id: &str) {
        let projects = self.projects();
        for project in projects {
            let tasks = self.store.tasks(project.id.clone()).unwrap_or_default();
            if tasks.iter().any(|task| task.id == id) {
                self.select_project(project.id.clone());
                self.section.set(Section::Board);
                self.open_task(id.to_string());
                self.refresh();
                return;
            }
        }
    }

    pub fn refresh_content(self: &Rc<Self>) {
        while let Some(child) = self.content_stack.first_child() {
            self.content_stack.remove(&child);
        }
        self.task_rows.borrow_mut().clear();
        let projects = self.projects();
        if projects.is_empty() {
            self.title.set_title("OpenBoard");
            self.title.set_subtitle("No projects yet");
            self.content_stack
                .add_named(&self.empty_page(), Some("empty"));
            self.content_stack.set_visible_child_name("empty");
            return;
        }
        let Some(project) = self.project() else {
            return;
        };
        self.title.set_title(&project.name);
        self.title.set_subtitle(self.section.get().title());
        let page = match self.section.get() {
            Section::Overview => self.overview_page(&project),
            Section::Board => board::build(self, &project),
            Section::Modules => self.modules_page(&project),
            Section::Labels => self.labels_page(&project),
        };
        self.content_stack
            .add_named(&page, Some(self.section.get().key()));
        self.content_stack
            .set_visible_child_name(self.section.get().key());
    }

    fn empty_page(self: &Rc<Self>) -> gtk::Widget {
        let page = adw::StatusPage::new();
        page.set_icon_name(Some("folder-open-symbolic"));
        page.set_title("No projects yet");
        page.set_description(Some(
            "Create a project, or bring one in from a JSON export.",
        ));
        let create = gtk::Button::with_label("Create Project");
        create.add_css_class("suggested-action");
        create.add_css_class("pill");
        let import = gtk::Button::with_label("Import JSON…");
        import.add_css_class("pill");
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        buttons.set_halign(gtk::Align::Center);
        buttons.append(&create);
        buttons.append(&import);
        page.set_child(Some(&buttons));
        let this = self.clone();
        create.connect_clicked(move |_| dialogs::new_project(&this));
        let this = self.clone();
        import.connect_clicked(move |_| dialogs::import_json(&this));
        page.upcast()
    }

    fn overview_page(self: &Rc<Self>, project: &Project) -> gtk::Widget {
        let scroller = gtk::ScrolledWindow::new();
        let clamp = adw::Clamp::new();
        clamp.set_maximum_size(1120);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 18);
        content.set_margin_top(24);
        content.set_margin_bottom(24);
        content.set_margin_start(24);
        content.set_margin_end(24);

        let identity = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        let icon_text = project_icon(project);
        let icon = gtk::Label::new(Some(&icon_text));
        icon.add_css_class("title-1");
        identity.append(&icon);
        let names = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let name = gtk::Label::new(Some(&project.name));
        name.add_css_class("title-1");
        name.set_xalign(0.0);
        names.append(&name);
        let details = gtk::Label::new(Some(if project.notes.is_empty() {
            &project.key
        } else {
            &project.notes
        }));
        details.set_xalign(0.0);
        details.set_wrap(true);
        details.add_css_class("dim-label");
        names.append(&details);
        identity.append(&names);
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        identity.append(&spacer);
        let edit = gtk::Button::from_icon_name("document-edit-symbolic");
        edit.add_css_class("flat");
        edit.set_tooltip_text(Some("Edit project"));
        let this = self.clone();
        let project_for_edit = project.clone();
        edit.connect_clicked(move |_| dialogs::edit_project(&this, &project_for_edit));
        identity.append(&edit);
        content.append(&identity);

        let tasks = self.store.tasks(project.id.clone()).unwrap_or_default();
        let open = tasks
            .iter()
            .filter(|task| task.status != TaskStatus::Done)
            .count();
        let done = tasks.len() - open;
        let overdue = tasks
            .iter()
            .filter(|task| task.status != TaskStatus::Done && is_overdue(task))
            .count();
        let lanes = self.lanes(project);
        let tiles = gtk::Grid::new();
        tiles.set_column_spacing(12);
        tiles.set_row_spacing(12);
        for (index, (value, label)) in [
            (open.to_string(), "Open tasks"),
            (done.to_string(), "Done"),
            (overdue.to_string(), "Overdue"),
            (lanes.len().to_string(), "Lanes"),
        ]
        .into_iter()
        .enumerate()
        {
            let frame = gtk::Frame::new(Some(label));
            frame.add_css_class("card");
            let number = gtk::Label::new(Some(&value));
            number.add_css_class("title-1");
            let boxed = gtk::Box::new(gtk::Orientation::Vertical, 2);
            boxed.set_margin_top(10);
            boxed.set_margin_bottom(10);
            boxed.set_margin_start(14);
            boxed.set_margin_end(14);
            boxed.append(&number);
            frame.set_child(Some(&boxed));
            tiles.attach(&frame, index as i32, 0, 1, 1);
        }
        content.append(&tiles);

        let progress_group = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let progress_title = gtk::Label::new(Some("Progress"));
        progress_title.add_css_class("heading");
        progress_title.set_xalign(0.0);
        progress_group.append(&progress_title);
        for lane in &lanes {
            let count = tasks.iter().filter(|task| task.lane_id == lane.id).count();
            let total = tasks.len().max(1);
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            let name = gtk::Label::new(Some(&lane.name));
            name.set_xalign(0.0);
            name.set_width_chars(14);
            let bar = gtk::ProgressBar::new();
            bar.set_fraction(count as f64 / total as f64);
            bar.set_hexpand(true);
            let value = gtk::Label::new(Some(&count.to_string()));
            value.add_css_class("dim-label");
            row.append(&name);
            row.append(&bar);
            row.append(&value);
            progress_group.append(&row);
        }
        content.append(&progress_group);

        let due = due_and_recent(self, project, &tasks);
        content.append(&due);

        let groups = gtk::Box::new(gtk::Orientation::Horizontal, 18);
        groups.set_homogeneous(true);
        groups.append(&self.label_group(project));
        groups.append(&self.module_group(project));
        content.append(&groups);

        clamp.set_child(Some(&content));
        scroller.set_child(Some(&clamp));
        scroller.upcast()
    }

    fn label_group(self: &Rc<Self>, project: &Project) -> gtk::Widget {
        let frame = gtk::Frame::new(Some("Labels"));
        frame.add_css_class("card");
        let list = gtk::Box::new(gtk::Orientation::Vertical, 6);
        list.set_margin_top(10);
        list.set_margin_bottom(10);
        list.set_margin_start(12);
        list.set_margin_end(12);
        let tasks = self.store.tasks(project.id.clone()).unwrap_or_default();
        let labels = self.labels(project);
        if labels.is_empty() {
            let empty = gtk::Label::new(Some("No labels yet"));
            empty.add_css_class("dim-label");
            empty.set_xalign(0.0);
            list.append(&empty);
        }
        for label in labels {
            let count = tasks
                .iter()
                .filter(|task| task.label_ids.contains(&label.id))
                .count();
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let dot = gtk::Label::new(Some("●"));
            dot.add_css_class(&format!("token-{}", label.color));
            let name = gtk::Label::new(Some(&label.name));
            name.set_xalign(0.0);
            name.set_hexpand(true);
            let count_label = gtk::Label::new(Some(&count.to_string()));
            count_label.add_css_class("dim-label");
            row.append(&dot);
            row.append(&name);
            row.append(&count_label);
            list.append(&row);
        }
        frame.set_child(Some(&list));
        frame.upcast()
    }

    fn module_group(self: &Rc<Self>, project: &Project) -> gtk::Widget {
        let frame = gtk::Frame::new(Some("Modules"));
        frame.add_css_class("card");
        let list = gtk::Box::new(gtk::Orientation::Vertical, 6);
        list.set_margin_top(10);
        list.set_margin_bottom(10);
        list.set_margin_start(12);
        list.set_margin_end(12);
        let tasks = self.store.tasks(project.id.clone()).unwrap_or_default();
        let modules = self.modules(project);
        if modules.is_empty() {
            let empty = gtk::Label::new(Some("No modules yet"));
            empty.add_css_class("dim-label");
            empty.set_xalign(0.0);
            list.append(&empty);
        }
        for module in modules {
            let all = tasks
                .iter()
                .filter(|task| task.module_id.as_ref() == Some(&module.id));
            let total = all.clone().count();
            let done = all.filter(|task| task.status == TaskStatus::Done).count();
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let name = gtk::Label::new(Some(&module.name));
            name.set_xalign(0.0);
            name.set_hexpand(true);
            let bar = gtk::ProgressBar::new();
            bar.set_fraction(if total == 0 {
                0.0
            } else {
                done as f64 / total as f64
            });
            bar.set_size_request(120, -1);
            let count = gtk::Label::new(Some(&format!("{done}/{total}")));
            count.add_css_class("dim-label");
            row.append(&name);
            row.append(&bar);
            row.append(&count);
            list.append(&row);
        }
        frame.set_child(Some(&list));
        frame.upcast()
    }

    fn modules_page(self: &Rc<Self>, project: &Project) -> gtk::Widget {
        let scroller = gtk::ScrolledWindow::new();
        let clamp = adw::Clamp::new();
        clamp.set_maximum_size(1120);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.set_margin_top(20);
        content.set_margin_bottom(20);
        content.set_margin_start(20);
        content.set_margin_end(20);
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let title = gtk::Label::new(Some("Modules"));
        title.add_css_class("title-2");
        title.set_xalign(0.0);
        title.set_hexpand(true);
        let add = gtk::Button::with_label("New Module");
        add.add_css_class("pill");
        header.append(&title);
        header.append(&add);
        content.append(&header);
        let this = self.clone();
        let project_for_add = project.clone();
        add.connect_clicked(move |_| dialogs::new_module(&this, &project_for_add));

        let tasks = self.store.tasks(project.id.clone()).unwrap_or_default();
        let modules = self.modules(project);
        if modules.is_empty() {
            let status = adw::StatusPage::new();
            status.set_icon_name(Some("view-list-bullet-symbolic"));
            status.set_title("No modules yet");
            status.set_description(Some(
                "Group related work like an epic and watch it progress.",
            ));
            content.append(&status);
        }
        for module in modules {
            let all = tasks
                .iter()
                .filter(|task| task.module_id.as_ref() == Some(&module.id));
            let total = all.clone().count();
            let done = all.filter(|task| task.status == TaskStatus::Done).count();
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            let names = gtk::Box::new(gtk::Orientation::Vertical, 1);
            let name = gtk::Label::new(Some(&module.name));
            name.add_css_class("heading");
            name.set_xalign(0.0);
            let description = gtk::Label::new(Some(&module.description));
            description.add_css_class("dim-label");
            description.set_xalign(0.0);
            names.append(&name);
            names.append(&description);
            names.set_hexpand(true);
            let bar = gtk::ProgressBar::new();
            bar.set_fraction(if total == 0 {
                0.0
            } else {
                done as f64 / total as f64
            });
            bar.set_size_request(180, -1);
            let count = gtk::Label::new(Some(&format!("{done}/{total}")));
            count.add_css_class("dim-label");
            row.append(&names);
            row.append(&bar);
            row.append(&count);
            let edit = gtk::Button::from_icon_name("document-edit-symbolic");
            edit.add_css_class("flat");
            edit.set_tooltip_text(Some("Edit module"));
            let this = self.clone();
            let module_for_edit = module.clone();
            edit.connect_clicked(move |_| dialogs::edit_module(&this, &module_for_edit));
            let delete = gtk::Button::from_icon_name("user-trash-symbolic");
            delete.add_css_class("flat");
            delete.set_tooltip_text(Some("Delete module"));
            let this = self.clone();
            let module_for_delete = module.clone();
            delete.connect_clicked(move |_| {
                if let Err(error) = this.store.delete_module(module_for_delete.id.clone()) {
                    this.show_error(&error.to_string());
                }
                this.refresh();
            });
            row.append(&edit);
            row.append(&delete);
            let frame = gtk::Frame::new(None);
            frame.add_css_class("card");
            frame.set_child(Some(&row));
            frame.set_margin_top(2);
            frame.set_margin_bottom(2);
            content.append(&frame);
        }
        clamp.set_child(Some(&content));
        scroller.set_child(Some(&clamp));
        scroller.upcast()
    }

    fn labels_page(self: &Rc<Self>, project: &Project) -> gtk::Widget {
        let scroller = gtk::ScrolledWindow::new();
        let clamp = adw::Clamp::new();
        clamp.set_maximum_size(1120);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.set_margin_top(20);
        content.set_margin_bottom(20);
        content.set_margin_start(20);
        content.set_margin_end(20);
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let title = gtk::Label::new(Some("Labels"));
        title.add_css_class("title-2");
        title.set_xalign(0.0);
        title.set_hexpand(true);
        let add = gtk::Button::with_label("New Label");
        add.add_css_class("pill");
        header.append(&title);
        header.append(&add);
        content.append(&header);
        let this = self.clone();
        let project_for_add = project.clone();
        add.connect_clicked(move |_| dialogs::new_label(&this, &project_for_add));

        let tasks = self.store.tasks(project.id.clone()).unwrap_or_default();
        let labels = self.labels(project);
        if labels.is_empty() {
            let status = adw::StatusPage::new();
            status.set_icon_name(Some("tag-symbolic"));
            status.set_title("No labels yet");
            status.set_description(Some(
                "Colored labels are per project; use them to group work.",
            ));
            content.append(&status);
        }
        for label in labels {
            let count = tasks
                .iter()
                .filter(|task| task.label_ids.contains(&label.id))
                .count();
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            let dot = gtk::Label::new(Some("●"));
            dot.add_css_class(&format!("token-{}", label.color));
            let name = gtk::Label::new(Some(&label.name));
            name.add_css_class("heading");
            name.set_xalign(0.0);
            name.set_hexpand(true);
            let count = gtk::Label::new(Some(&format!("{count} tasks")));
            count.add_css_class("dim-label");
            row.append(&dot);
            row.append(&name);
            row.append(&count);
            let delete = gtk::Button::from_icon_name("user-trash-symbolic");
            delete.add_css_class("flat");
            delete.set_tooltip_text(Some("Delete label"));
            let this = self.clone();
            let label_for_delete = label.clone();
            delete.connect_clicked(move |_| {
                if let Err(error) = this.store.delete_label(label_for_delete.id.clone()) {
                    this.show_error(&error.to_string());
                }
                this.refresh();
            });
            row.append(&delete);
            let frame = gtk::Frame::new(None);
            frame.add_css_class("card");
            frame.set_child(Some(&row));
            frame.set_margin_top(2);
            frame.set_margin_bottom(2);
            content.append(&frame);
        }
        clamp.set_child(Some(&content));
        scroller.set_child(Some(&clamp));
        scroller.upcast()
    }
}

fn project_row(project: &Project, selected: bool) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.set_activatable(true);
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    content.set_margin_top(8);
    content.set_margin_bottom(8);
    content.set_margin_start(10);
    content.set_margin_end(10);
    let icon_text = project_icon(project);
    let icon = gtk::Label::new(Some(&icon_text));
    icon.add_css_class("title-3");
    let names = gtk::Box::new(gtk::Orientation::Vertical, 1);
    let name = gtk::Label::new(Some(&project.name));
    name.set_xalign(0.0);
    name.set_ellipsize(gtk::pango::EllipsizeMode::End);
    if selected {
        name.add_css_class("heading");
    }
    let key = gtk::Label::new(Some(&project.key));
    key.set_xalign(0.0);
    key.add_css_class("caption");
    key.add_css_class("dim-label");
    names.append(&name);
    names.append(&key);
    content.append(&icon);
    content.append(&names);
    row.set_child(Some(&content));
    if selected {
        row.add_css_class("selected-project");
    }
    row
}

fn section_row(section: Section, selected: bool) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.set_activatable(true);
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    content.set_margin_top(6);
    content.set_margin_bottom(6);
    content.set_margin_start(26);
    content.set_margin_end(10);
    let icon = gtk::Image::from_icon_name(section.icon());
    let label = gtk::Label::new(Some(section.title()));
    label.set_xalign(0.0);
    if selected {
        label.add_css_class("heading");
        row.add_css_class("selected-section");
    }
    content.append(&icon);
    content.append(&label);
    row.set_child(Some(&content));
    row
}

fn project_icon(project: &Project) -> String {
    let icon = project.icon.trim();
    if icon.is_empty() {
        return project
            .name
            .chars()
            .next()
            .map(|character| character.to_uppercase().to_string())
            .unwrap_or_else(|| "•".into());
    }
    // Sample data and older exports carry SF Symbol names. Map the common ones to emoji so the
    // Linux app shows a picture rather than an English word.
    let mapped = match icon {
        "hammer" => "🔨",
        "globe" => "🌐",
        "house" => "🏠",
        "graduationcap" => "🎓",
        "doc.text" => "📄",
        "folder" => "📁",
        "star" | "star.fill" => "⭐",
        "heart" | "heart.fill" => "❤️",
        "leaf" => "🌿",
        "rocket" => "🚀",
        "book" => "📚",
        "cart" => "🛒",
        "camera" => "📷",
        "music.note" => "🎵",
        "chevron.left.forwardslash.chevron.right" => "💻",
        "terminal" => "⌨️",
        "briefcase" => "💼",
        "calendar" => "📅",
        "checkmark.circle" => "✅",
        "flag" => "🚩",
        "lightbulb" => "💡",
        "paintbrush" => "🎨",
        "pencil" => "✏️",
        "tag" => "🏷️",
        "airplane" => "✈️",
        "gift" => "🎁",
        "building.2" => "🏢",
        "map" => "🗺️",
        "gamecontroller" => "🎮",
        _ => icon,
    };
    if mapped.chars().count() > 3 && mapped.chars().all(|c| c.is_ascii_graphic() || c == '.') {
        "📁".to_string()
    } else {
        mapped.to_string()
    }
}

fn due_and_recent(window: &Rc<Window>, project: &Project, tasks: &[TaskItem]) -> gtk::Widget {
    let scroller = gtk::Box::new(gtk::Orientation::Horizontal, 18);
    scroller.set_homogeneous(true);
    let due_frame = gtk::Frame::new(Some("Due soon"));
    due_frame.add_css_class("card");
    let due_list = gtk::Box::new(gtk::Orientation::Vertical, 4);
    due_list.set_margin_top(8);
    due_list.set_margin_bottom(8);
    due_list.set_margin_start(12);
    due_list.set_margin_end(12);
    let mut due: Vec<&TaskItem> = tasks
        .iter()
        .filter(|task| task.status != TaskStatus::Done && task.due_date.is_some())
        .collect();
    due.sort_by_key(|task| task.due_date.clone());
    if due.is_empty() {
        let empty = gtk::Label::new(Some("Nothing due"));
        empty.add_css_class("dim-label");
        empty.set_xalign(0.0);
        due_list.append(&empty);
    }
    for task in due.into_iter().take(6) {
        let row = task_open_row(window, project, task);
        due_list.append(&row);
    }
    due_frame.set_child(Some(&due_list));

    let recent_frame = gtk::Frame::new(Some("Recently completed"));
    recent_frame.add_css_class("card");
    let recent_list = gtk::Box::new(gtk::Orientation::Vertical, 4);
    recent_list.set_margin_top(8);
    recent_list.set_margin_bottom(8);
    recent_list.set_margin_start(12);
    recent_list.set_margin_end(12);
    let mut done: Vec<&TaskItem> = tasks
        .iter()
        .filter(|task| task.status == TaskStatus::Done)
        .collect();
    done.sort_by_key(|task| std::cmp::Reverse(task.completed_at));
    if done.is_empty() {
        let empty = gtk::Label::new(Some("Nothing completed yet"));
        empty.add_css_class("dim-label");
        empty.set_xalign(0.0);
        recent_list.append(&empty);
    }
    for task in done.into_iter().take(6) {
        let row = task_open_row(window, project, task);
        recent_list.append(&row);
    }
    recent_frame.set_child(Some(&recent_list));

    scroller.append(&due_frame);
    scroller.append(&recent_frame);
    scroller.upcast()
}

pub fn task_open_row(window: &Rc<Window>, project: &Project, task: &TaskItem) -> gtk::Widget {
    let button = gtk::Button::new();
    button.add_css_class("flat");
    button.set_halign(gtk::Align::Fill);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let id = gtk::Label::new(Some(&task.id));
    id.add_css_class("caption");
    id.add_css_class("dim-label");
    let title = gtk::Label::new(Some(&task.title));
    title.set_xalign(0.0);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title.set_hexpand(true);
    row.append(&id);
    row.append(&title);
    button.set_child(Some(&row));
    let this = window.clone();
    let project_id = project.id.clone();
    let task_id = task.id.clone();
    button.connect_clicked(move |_| {
        let this = this.clone();
        if this.project.borrow().as_deref() != Some(project_id.as_str()) {
            *this.project.borrow_mut() = Some(project_id.clone());
        }
        this.section.set(Section::Board);
        this.open_task(task_id.clone());
        this.refresh();
    });
    button.upcast()
}

fn is_overdue(task: &TaskItem) -> bool {
    let today = today();
    task.due_date
        .as_deref()
        .is_some_and(|due| due < today.as_str())
}

pub fn today() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = now / 86_400;
    // Civil date from days since the Unix epoch (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

fn app_menu() -> gio::Menu {
    let menu = gio::Menu::new();
    let file = gio::Menu::new();
    file.append(Some("New Task"), Some("win.new-task"));
    file.append(Some("New Project"), Some("win.new-project"));
    file.append(Some("Search…"), Some("win.search"));
    file.append(Some("Settings…"), Some("win.settings"));
    file.append(Some("Quit"), Some("win.quit"));
    menu.append_submenu(Some("OpenBoard"), &file);
    menu
}

fn sync_popover() -> gtk::Popover {
    let popover = gtk::Popover::new();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.set_margin_top(10);
    content.set_margin_bottom(10);
    content.set_margin_start(10);
    content.set_margin_end(10);
    let sync = gtk::Button::with_label("Sync Now");
    sync.add_css_class("flat");
    let settings = gtk::Button::with_label("Settings…");
    settings.add_css_class("flat");
    let commit = gtk::Button::with_label("Commit Now");
    commit.add_css_class("flat");
    content.append(&sync);
    content.append(&commit);
    content.append(&settings);
    popover.set_child(Some(&content));
    // Button callbacks are attached by the window after construction; these are placeholders that
    // route through the application actions, which are installed with the same ids.
    sync.set_action_name(Some("win.sync-now"));
    commit.set_action_name(Some("win.commit-now"));
    settings.set_action_name(Some("win.settings"));
    popover
}

fn gio_action<F>(name: &str, callback: F) -> gio::ActionEntry<adw::ApplicationWindow>
where
    F: Fn() + 'static,
{
    gio::ActionEntry::builder(name)
        .activate(move |_, _, _| callback())
        .build()
}

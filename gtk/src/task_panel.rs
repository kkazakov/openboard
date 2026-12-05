//! The trailing task inspector: Details, source/preview notes, property editing, and History loaded
//! from git on demand.

use std::rc::Rc;
use std::sync::mpsc::channel;

use gtk::glib;
use gtk::prelude::*;
use libadwaita as adw;

use openboard_core::{Priority, TaskChange, TaskItem, TaskKind};

use crate::board::{kind_label, priority_label};
use crate::markdown;
use crate::window::Window;

pub fn build(window: &Rc<Window>) {
    while let Some(child) = window.inspector_host.first_child() {
        window.inspector_host.remove(&child);
    }
    window.notes_view.borrow_mut().take();
    window.preview_button.borrow_mut().take();
    window.inspector_stack.borrow_mut().take();
    let Some(task) = window.current_task() else {
        window.inspector_host.set_visible(false);
        return;
    };
    let Some(_project) = window.project() else {
        return;
    };

    let header = adw::HeaderBar::new();
    header.set_show_start_title_buttons(false);
    header.set_show_end_title_buttons(false);
    let title_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let id_label = gtk::Label::new(Some(&task.id));
    id_label.set_xalign(0.0);
    id_label.add_css_class("caption");
    id_label.add_css_class("dim-label");
    id_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let title_label = gtk::Label::new(Some(&task.title));
    title_label.set_xalign(0.0);
    title_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title_label.set_max_width_chars(26);
    title_box.append(&id_label);
    title_box.append(&title_label);
    header.set_title_widget(Some(&title_box));
    let close = gtk::Button::from_icon_name("window-close-symbolic");
    close.set_tooltip_text(Some("Close inspector"));
    let this = window.clone();
    close.connect_clicked(move |_| this.close_inspector());
    header.pack_start(&close);
    let archive = gtk::Button::from_icon_name("archive-symbolic");
    archive.set_tooltip_text(Some(if task.archived_at.is_some() {
        "Restore task"
    } else {
        "Archive task"
    }));
    let this = window.clone();
    let task_for_archive = task.clone();
    archive.connect_clicked(move |_| {
        let result = if task_for_archive.archived_at.is_some() {
            this.store.restore_task(task_for_archive.id.clone())
        } else {
            this.store.archive_task(task_for_archive.id.clone())
        };
        if let Err(error) = result {
            this.show_error(&error.to_string());
        }
        this.close_inspector();
        this.refresh();
    });
    header.pack_end(&archive);

    let switcher = gtk::StackSwitcher::new();
    let stack = gtk::Stack::new();
    stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    stack.set_transition_duration(120);
    switcher.set_stack(Some(&stack));
    let pages = gtk::Box::new(gtk::Orientation::Vertical, 0);
    pages.append(&switcher);
    pages.append(&stack);
    pages.set_vexpand(true);

    let details = details_page(window, &task);
    stack.add_titled(&details, Some("details"), "Details");
    let history = history_page(window, &task);
    stack.add_titled(&history, Some("history"), "History");
    stack.set_visible_child_name("details");
    *window.inspector_stack.borrow_mut() = Some(stack.clone());

    let outer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    outer.append(&header);
    outer.append(&pages);
    outer.set_size_request(340, -1);
    window.inspector_host.append(&outer);
    window.inspector_host.set_visible(true);
}

fn details_page(window: &Rc<Window>, task: &TaskItem) -> gtk::Widget {
    let Some(project) = window.project() else {
        return gtk::Box::new(gtk::Orientation::Vertical, 0).upcast();
    };
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_vexpand(true);
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_propagate_natural_width(false);
    scroller.set_max_content_width(330);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_top(12);
    content.set_margin_bottom(18);
    content.set_margin_start(14);
    content.set_margin_end(14);

    let title_label = gtk::Label::new(Some(&format!("{} · {}", task.id, project.name)));
    title_label.set_xalign(0.0);
    title_label.add_css_class("caption");
    title_label.add_css_class("dim-label");
    content.append(&title_label);

    let title_entry = gtk::Entry::new();
    title_entry.set_text(&task.title);
    title_entry.add_css_class("title-3");
    title_entry.set_width_chars(12);
    content.append(&title_entry);
    let this = window.clone();
    let task_for_title = task.clone();
    title_entry.connect_activate(move |entry| {
        save_title(&this, &task_for_title, entry.text().to_string());
    });
    let this = window.clone();
    let task_for_focus = task.clone();
    let title_for_focus = title_entry.clone();
    let focus = gtk::EventControllerFocus::new();
    focus.connect_leave(move |_| {
        save_title(&this, &task_for_focus, title_for_focus.text().to_string());
    });
    title_entry.add_controller(focus);

    let properties = gtk::Box::new(gtk::Orientation::Vertical, 4);
    properties.add_css_class("property-list");

    let lanes = window.lanes(&project);
    let lane_names: Vec<String> = lanes.iter().map(|lane| lane.name.clone()).collect();
    let status =
        gtk::DropDown::from_strings(&lane_names.iter().map(String::as_str).collect::<Vec<_>>());
    if let Some(index) = lanes.iter().position(|lane| lane.id == task.lane_id) {
        status.set_selected(index as u32);
    }
    let this = window.clone();
    let task_for_status = task.clone();
    let lanes_for_status = lanes.clone();
    status.connect_selected_notify(move |dropdown| {
        let Some(lane) = lanes_for_status.get(dropdown.selected() as usize) else {
            return;
        };
        if lane.id == task_for_status.lane_id {
            return;
        }
        if let Err(error) = this
            .store
            .move_task(task_for_status.id.clone(), lane.id.clone(), 0)
        {
            this.show_error(&error.to_string());
        }
        this.refresh();
    });
    properties.append(&property_row("Status", &status));

    let kinds = [
        TaskKind::Task,
        TaskKind::Bug,
        TaskKind::Feature,
        TaskKind::Improvement,
    ];
    let kind = gtk::DropDown::from_strings(&["Task", "Bug", "Feature", "Improvement"]);
    kind.set_selected(kinds.iter().position(|k| *k == task.kind).unwrap_or(0) as u32);
    let this = window.clone();
    let task_for_kind = task.clone();
    kind.connect_selected_notify(move |dropdown| {
        let kind = kinds[dropdown.selected() as usize];
        let mut edited = task_for_kind.clone();
        edited.kind = kind;
        if let Err(error) = this.store.update_task(edited) {
            this.show_error(&error.to_string());
        }
        this.refresh();
    });
    properties.append(&property_row("Type", &kind));

    let priorities = [
        Priority::NoPriority,
        Priority::Low,
        Priority::Medium,
        Priority::High,
        Priority::Urgent,
    ];
    let priority = gtk::DropDown::from_strings(&["No priority", "Low", "Medium", "High", "Urgent"]);
    priority.set_selected(
        priorities
            .iter()
            .position(|p| *p == task.priority)
            .unwrap_or(0) as u32,
    );
    let this = window.clone();
    let task_for_priority = task.clone();
    priority.connect_selected_notify(move |dropdown| {
        let priority = priorities[dropdown.selected() as usize];
        let mut edited = task_for_priority.clone();
        edited.priority = priority;
        if let Err(error) = this.store.update_task(edited) {
            this.show_error(&error.to_string());
        }
        this.refresh();
    });
    properties.append(&property_row("Priority", &priority));

    let due = gtk::Entry::new();
    due.set_placeholder_text(Some("YYYY-MM-DD"));
    due.set_width_chars(12);
    if let Some(date) = &task.due_date {
        due.set_text(date);
    }
    let this = window.clone();
    let task_for_due = task.clone();
    let save_due = {
        let this = this.clone();
        let task = task_for_due.clone();
        let due = due.clone();
        move || {
            let text = due.text().to_string();
            let date = if text.trim().is_empty() {
                None
            } else {
                Some(text.trim().to_string())
            };
            if date == task.due_date {
                return;
            }
            let mut edited = task.clone();
            edited.due_date = date;
            if let Err(error) = this.store.update_task(edited) {
                this.show_error(&error.to_string());
            }
            this.refresh();
        }
    };
    let save_due_activate = save_due.clone();
    due.connect_activate(move |_| save_due_activate());
    let save_due_leave = save_due.clone();
    let due_focus = gtk::EventControllerFocus::new();
    due_focus.connect_leave(move |_| save_due_leave());
    due.add_controller(due_focus);
    properties.append(&property_row("Due date", &due));

    let modules = window.modules(&project);
    let mut module_names = vec!["No module".to_string()];
    module_names.extend(modules.iter().map(|module| module.name.clone()));
    let module =
        gtk::DropDown::from_strings(&module_names.iter().map(String::as_str).collect::<Vec<_>>());
    let module_index = task
        .module_id
        .as_ref()
        .and_then(|id| modules.iter().position(|module| &module.id == id))
        .map(|index| index + 1)
        .unwrap_or(0);
    module.set_selected(module_index as u32);
    let this = window.clone();
    let task_for_module = task.clone();
    let modules_for_select = modules.clone();
    module.connect_selected_notify(move |dropdown| {
        let selected = dropdown.selected() as usize;
        let module_id = if selected == 0 {
            None
        } else {
            modules_for_select
                .get(selected - 1)
                .map(|module| module.id.clone())
        };
        let mut edited = task_for_module.clone();
        edited.module_id = module_id;
        if let Err(error) = this.store.update_task(edited) {
            this.show_error(&error.to_string());
        }
        this.refresh();
    });
    properties.append(&property_row("Module", &module));

    let labels = window.labels(&project);
    let labels_button = gtk::MenuButton::new();
    let labels_text = if task.label_ids.is_empty() {
        "None".to_string()
    } else {
        labels
            .iter()
            .filter(|label| task.label_ids.contains(&label.id))
            .map(|label| label.name.clone())
            .collect::<Vec<_>>()
            .join(", ")
    };
    labels_button.set_label(&labels_text);
    let popover = gtk::Popover::new();
    let label_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
    label_box.set_margin_top(8);
    label_box.set_margin_bottom(8);
    label_box.set_margin_start(8);
    label_box.set_margin_end(8);
    let checks: Rc<std::cell::RefCell<Vec<(String, gtk::CheckButton)>>> =
        Rc::new(std::cell::RefCell::new(Vec::new()));
    for label in &labels {
        let check = gtk::CheckButton::with_label(&label.name);
        check.set_active(task.label_ids.contains(&label.id));
        checks.borrow_mut().push((label.id.clone(), check.clone()));
        label_box.append(&check);
    }
    if labels.is_empty() {
        label_box.append(&gtk::Label::new(Some("No labels yet")));
    }
    let this = window.clone();
    let task_for_labels = task.clone();
    let checks_for_toggle = checks.clone();
    for (_, check) in checks.borrow().iter() {
        let this = this.clone();
        let task_id = task_for_labels.id.clone();
        let checks_for_toggle = checks_for_toggle.clone();
        check.connect_toggled(move |_| {
            let ids: Vec<String> = checks_for_toggle
                .borrow()
                .iter()
                .filter(|(_, check)| check.is_active())
                .map(|(id, _)| id.clone())
                .collect();
            if let Err(error) = this.store.set_task_labels(task_id.clone(), ids) {
                this.show_error(&error.to_string());
            }
            this.refresh();
        });
    }
    popover.set_child(Some(&label_box));
    labels_button.set_popover(Some(&popover));
    properties.append(&property_row("Labels", &labels_button));
    content.append(&properties);

    content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    let notes_header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let notes_title = gtk::Label::new(Some("Notes"));
    notes_title.add_css_class("heading");
    notes_title.set_xalign(0.0);
    notes_title.set_hexpand(true);
    let source = gtk::ToggleButton::with_label("Source");
    let preview = gtk::ToggleButton::with_label("Preview");
    preview.set_group(Some(&source));
    source.set_active(true);
    *window.preview_button.borrow_mut() = Some(preview.clone());
    notes_header.append(&notes_title);
    notes_header.append(&source);
    notes_header.append(&preview);
    content.append(&notes_header);

    let notes_stack = gtk::Stack::new();
    notes_stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    notes_stack.set_transition_duration(100);

    let text_view = gtk::TextView::new();
    text_view.set_wrap_mode(gtk::WrapMode::WordChar);
    text_view.set_monospace(false);
    text_view.set_top_margin(8);
    text_view.set_bottom_margin(8);
    text_view.set_left_margin(8);
    text_view.set_right_margin(8);
    text_view.buffer().set_text(&task.notes);
    text_view.add_css_class("notes-source");
    *window.notes_view.borrow_mut() = Some(text_view.clone());
    let notes_scroller = gtk::ScrolledWindow::new();
    notes_scroller.set_min_content_height(220);
    notes_scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    notes_scroller.set_propagate_natural_width(false);
    notes_scroller.set_max_content_width(320);
    notes_scroller.set_child(Some(&text_view));
    notes_stack.add_named(&notes_scroller, Some("source"));

    let preview_scroller = gtk::ScrolledWindow::new();
    preview_scroller.set_min_content_height(220);
    preview_scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    preview_scroller.set_propagate_natural_width(false);
    preview_scroller.set_max_content_width(320);
    preview_scroller.set_child(Some(&markdown::preview(&task.notes)));
    notes_stack.add_named(&preview_scroller, Some("preview"));
    notes_stack.set_visible_child_name("source");
    content.append(&notes_stack);

    let buffer = text_view.buffer();
    let this = window.clone();
    buffer.connect_changed(move |_| {
        schedule_notes_save(&this);
    });
    let this = window.clone();
    let notes_focus = gtk::EventControllerFocus::new();
    notes_focus.connect_leave(move |_| this.save_notes_now());
    text_view.add_controller(notes_focus);

    let this = window.clone();
    let preview_for_click = preview_scroller.clone();
    let view_for_preview = text_view.clone();
    let notes_stack_for_preview = notes_stack.clone();
    preview.connect_toggled(move |button| {
        if !button.is_active() {
            return;
        }
        this.save_notes_now();
        let buffer = view_for_preview.buffer();
        let text = buffer
            .text(&buffer.start_iter(), &buffer.end_iter(), false)
            .to_string();
        preview_for_click.set_child(Some(&markdown::preview(&text)));
        notes_stack_for_preview.set_visible_child_name("preview");
    });
    let notes_stack_for_source = notes_stack.clone();
    source.connect_toggled(move |button| {
        if button.is_active() {
            notes_stack_for_source.set_visible_child_name("source");
        }
    });

    let saved = gtk::Label::new(Some(
        "Saves after a pause, on leaving the field, or when you switch tasks.",
    ));
    saved.add_css_class("caption");
    saved.add_css_class("dim-label");
    saved.set_xalign(0.0);
    content.append(&saved);

    scroller.set_child(Some(&content));
    scroller.upcast()
}

fn property_row(label: &str, control: &impl IsA<gtk::Widget>) -> gtk::Widget {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    row.set_margin_top(2);
    row.set_margin_bottom(2);
    let name = gtk::Label::new(Some(label));
    name.set_xalign(0.0);
    name.set_width_chars(8);
    name.add_css_class("dim-label");
    control.as_ref().set_hexpand(true);
    control.as_ref().set_halign(gtk::Align::Fill);
    row.append(&name);
    row.append(control);
    row.upcast()
}

fn save_title(window: &Rc<Window>, task: &TaskItem, title: String) {
    let title = title.trim().to_string();
    if title.is_empty() || title == task.title {
        return;
    }
    window.save_notes_now();
    let mut edited = task.clone();
    edited.title = title;
    if let Err(error) = window.store.update_task(edited) {
        window.show_error(&error.to_string());
    }
    window.refresh();
}

fn schedule_notes_save(window: &Rc<Window>) {
    window.notes_dirty.set(true);
    let generation = window.notes_generation.get() + 1;
    window.notes_generation.set(generation);
    let this = window.clone();
    glib::timeout_add_seconds_local_once(2, move || {
        if this.notes_generation.get() == generation {
            this.save_notes_now();
        }
    });
}

fn history_page(window: &Rc<Window>, task: &TaskItem) -> gtk::Widget {
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_vexpand(true);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 4);
    content.set_margin_top(10);
    content.set_margin_bottom(16);
    content.set_margin_start(12);
    content.set_margin_end(12);
    let spinner = gtk::Spinner::new();
    spinner.start();
    spinner.set_margin_top(24);
    spinner.set_halign(gtk::Align::Center);
    let loading = gtk::Label::new(Some("Loading history from git…"));
    loading.add_css_class("dim-label");
    loading.set_margin_top(6);
    let loading_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    loading_box.append(&spinner);
    loading_box.append(&loading);
    content.append(&loading_box);
    scroller.set_child(Some(&content));

    let (tx, rx) = channel();
    let store = window.store.clone();
    let task_id = task.id.clone();
    std::thread::spawn(move || {
        let result = store
            .task_history(task_id)
            .map_err(|error| error.to_string());
        let _ = tx.send(result);
    });
    let task_id_for_rows = task.id.clone();
    let content_for_rows = content.clone();
    let window_clone = window.clone();
    glib::timeout_add_local(std::time::Duration::from_millis(120), move || {
        match rx.try_recv() {
            Ok(result) => {
                content_for_rows.remove(&loading_box);
                match result {
                    Ok(changes) => fill_history(
                        &content_for_rows,
                        &window_clone,
                        &task_id_for_rows,
                        &changes,
                    ),
                    Err(error) => {
                        let label =
                            gtk::Label::new(Some(&format!("Could not read history: {error}")));
                        label.set_wrap(true);
                        label.add_css_class("dim-label");
                        content_for_rows.append(&label);
                    }
                }
                glib::ControlFlow::Break
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
        }
    });
    scroller.upcast()
}

fn fill_history(content: &gtk::Box, window: &Rc<Window>, task_id: &str, changes: &[TaskChange]) {
    if changes.is_empty() {
        let empty = gtk::Label::new(Some("No history yet"));
        empty.add_css_class("dim-label");
        empty.set_margin_top(16);
        content.append(&empty);
        return;
    }
    for change in changes {
        let row = gtk::Box::new(gtk::Orientation::Vertical, 2);
        row.set_margin_top(6);
        row.set_margin_bottom(6);
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let field = gtk::Label::new(Some(&field_name(&change.field)));
        field.add_css_class("heading");
        field.set_xalign(0.0);
        let time = gtk::Label::new(Some(&format_time(change.at)));
        time.add_css_class("caption");
        time.add_css_class("dim-label");
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        top.append(&field);
        top.append(&spacer);
        top.append(&time);
        row.append(&top);
        if !change.old_value.is_empty() || !change.new_value.is_empty() {
            let values = if change.old_value.is_empty() {
                change.new_value.clone()
            } else if change.new_value.is_empty() {
                change.old_value.clone()
            } else {
                format!("{} → {}", change.old_value, change.new_value)
            };
            let text = gtk::Label::new(Some(&values));
            text.set_xalign(0.0);
            text.set_wrap(true);
            text.add_css_class("caption");
            row.append(&text);
        }
        if change.field == "notes" {
            let open = gtk::Button::with_label("Open task");
            open.add_css_class("flat");
            open.set_halign(gtk::Align::Start);
            let this = window.clone();
            let task_id = task_id.to_string();
            open.connect_clicked(move |_| this.open_task(task_id.clone()));
            row.append(&open);
        }
        content.append(&row);
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    }
}

fn field_name(field: &str) -> String {
    match field {
        "created" => "Created".into(),
        "title" => "Title".into(),
        "notes" => "Notes".into(),
        "status" => "Status".into(),
        "type" => "Type".into(),
        "priority" => "Priority".into(),
        "due date" => "Due date".into(),
        "module" => "Module".into(),
        "cycle" => "Cycle".into(),
        "labels" => "Labels".into(),
        "archived" => "Archived".into(),
        "restored" => "Restored".into(),
        other => other.to_string(),
    }
}

fn format_time(millis: i64) -> String {
    let seconds = millis / 1000;
    let Ok(time) = glib::DateTime::from_unix_local(seconds) else {
        return String::new();
    };
    time.format("%Y-%m-%d %H:%M")
        .map(|text| text.to_string())
        .unwrap_or_default()
}

#[allow(dead_code)]
fn type_label(kind: TaskKind) -> &'static str {
    kind_label(kind)
}

#[allow(dead_code)]
fn priority_name(priority: Priority) -> &'static str {
    priority_label(priority)
}

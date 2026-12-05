//! Dialogs: new and edited work items, projects, lanes, labels, modules, filters, archived tasks,
//! search, settings, and JSON import/export. They are real core flows, with values retained on error.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gtk::prelude::*;
use gtk::{gio, glib};
use libadwaita as adw;
use libadwaita::prelude::*;

use openboard_core::{
    ImportMode, NewProject, Priority, Project, ProjectStore, SyncState, TaskItem, TaskKind,
    TaskStatus, ThemeMode,
};

use crate::config::Config;
use crate::window::{Section, Window};

fn dialog(title: &str, width: i32, height: i32) -> (adw::Dialog, gtk::Box) {
    let dialog = adw::Dialog::new();
    dialog.set_title(title);
    dialog.set_content_width(width);
    dialog.set_content_height(height);
    let form = gtk::Box::new(gtk::Orientation::Vertical, 10);
    form.set_margin_top(16);
    form.set_margin_bottom(16);
    form.set_margin_start(16);
    form.set_margin_end(16);
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_child(Some(&form));
    dialog.set_child(Some(&scroller));
    (dialog, form)
}

fn heading(text: &str) -> gtk::Widget {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.add_css_class("title-3");
    label.upcast()
}

fn labeled(text: &str, widget: &impl IsA<gtk::Widget>) -> gtk::Widget {
    let field = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.add_css_class("caption");
    label.add_css_class("dim-label");
    field.append(&label);
    widget.as_ref().set_hexpand(true);
    field.append(widget);
    field.upcast()
}

fn buttons(primary: &str, cancel: &impl IsA<gtk::Widget>) -> (gtk::Box, gtk::Button) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.set_halign(gtk::Align::End);
    row.set_margin_top(6);
    let cancel = cancel.clone().upcast::<gtk::Widget>();
    cancel.set_hexpand(false);
    let button = gtk::Button::with_label(primary);
    button.add_css_class("suggested-action");
    row.append(&cancel);
    row.append(&button);
    (row, button)
}

fn error_line() -> gtk::Label {
    let label = gtk::Label::new(None);
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.add_css_class("error");
    label.set_visible(false);
    label
}

fn show_error(label: &gtk::Label, message: &str) {
    label.set_text(message);
    label.set_visible(true);
}

pub fn new_task(window: &Rc<Window>, lane: Option<String>) {
    let Some(project) = window.project() else {
        return;
    };
    let lanes = window.lanes(&project);
    if lanes.is_empty() {
        return;
    }
    let (dialog, form) = dialog("New Task", 560, 620);
    form.append(&heading("New Task"));
    let title = gtk::Entry::new();
    title.set_placeholder_text(Some("What needs doing?"));
    form.append(&labeled("Title", &title));

    let lane_names: Vec<&str> = lanes.iter().map(|lane| lane.name.as_str()).collect();
    let lane_dropdown = gtk::DropDown::from_strings(&lane_names);
    let default_lane = lane
        .as_ref()
        .and_then(|id| lanes.iter().position(|candidate| &candidate.id == id))
        .or_else(|| {
            lanes
                .iter()
                .position(|candidate| candidate.status == TaskStatus::Todo)
        })
        .unwrap_or(0);
    lane_dropdown.set_selected(default_lane as u32);
    form.append(&labeled("Lane", &lane_dropdown));

    let kind = gtk::DropDown::from_strings(&["Task", "Bug", "Feature", "Improvement"]);
    let priority = gtk::DropDown::from_strings(&["No priority", "Low", "Medium", "High", "Urgent"]);
    let type_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    type_row.set_homogeneous(true);
    type_row.append(&labeled("Type", &kind));
    type_row.append(&labeled("Priority", &priority));
    form.append(&type_row);

    let due = gtk::Entry::new();
    due.set_placeholder_text(Some("YYYY-MM-DD (optional)"));
    form.append(&labeled("Due date", &due));

    let modules = window.modules(&project);
    let mut module_names = vec!["No module".to_string()];
    module_names.extend(modules.iter().map(|module| module.name.clone()));
    let module =
        gtk::DropDown::from_strings(&module_names.iter().map(String::as_str).collect::<Vec<_>>());
    form.append(&labeled("Module", &module));

    let labels = window.labels(&project);
    let checks_ref: Rc<RefCell<Vec<(String, gtk::CheckButton)>>> =
        Rc::new(RefCell::new(Vec::new()));
    if !labels.is_empty() {
        let label_title = gtk::Label::new(Some("Labels"));
        label_title.set_xalign(0.0);
        label_title.add_css_class("caption");
        label_title.add_css_class("dim-label");
        form.append(&label_title);
        let checks = gtk::Box::new(gtk::Orientation::Vertical, 2);
        for label in &labels {
            let check = gtk::CheckButton::with_label(&label.name);
            checks_ref
                .borrow_mut()
                .push((label.id.clone(), check.clone()));
            checks.append(&check);
        }
        form.append(&checks);
    }

    let notes = gtk::TextView::new();
    notes.set_wrap_mode(gtk::WrapMode::WordChar);
    notes.set_top_margin(6);
    notes.set_bottom_margin(6);
    notes.set_left_margin(6);
    notes.set_right_margin(6);
    let notes_scroller = gtk::ScrolledWindow::new();
    notes_scroller.set_min_content_height(130);
    notes_scroller.set_child(Some(&notes));
    form.append(&labeled("Notes (Markdown)", &notes_scroller));

    let error = error_line();
    form.append(&error);
    let cancel = gtk::Button::with_label("Cancel");
    let (button_row, create) = buttons("Create", &cancel);
    form.append(&button_row);
    let create_for_enter = create.clone();
    title.connect_activate(move |_| create_for_enter.emit_clicked());
    let create_for_due_enter = create.clone();
    due.connect_activate(move |_| create_for_due_enter.emit_clicked());

    let dialog_for_cancel = dialog.clone();
    cancel.connect_clicked(move |_| {
        dialog_for_cancel.close();
    });
    let this = window.clone();
    let dialog_for_create = dialog.clone();
    let lanes_for_create = lanes.clone();
    let modules_for_create = modules.clone();
    let project_for_create = project.clone();
    let labels_ref = checks_ref.clone();
    create.connect_clicked(move |_| {
        let title_text = title.text().trim().to_string();
        if title_text.is_empty() {
            show_error(&error, "Give the task a title.");
            return;
        }
        let lane = lanes_for_create[lane_dropdown.selected() as usize].clone();
        let created = match this.store.create_task(lane.id.clone(), title_text, false) {
            Ok(task) => task,
            Err(error_value) => {
                show_error(&error, &error_value.to_string());
                return;
            }
        };
        let selected_module = module.selected() as usize;
        let module_id = if selected_module == 0 {
            None
        } else {
            modules_for_create
                .get(selected_module - 1)
                .map(|module| module.id.clone())
        };
        let label_ids: Vec<String> = labels_ref
            .borrow()
            .iter()
            .filter(|(_, check)| check.is_active())
            .map(|(id, _)| id.clone())
            .collect();
        let mut edited = created.clone();
        edited.kind = [
            TaskKind::Task,
            TaskKind::Bug,
            TaskKind::Feature,
            TaskKind::Improvement,
        ][kind.selected() as usize];
        edited.priority = [
            Priority::NoPriority,
            Priority::Low,
            Priority::Medium,
            Priority::High,
            Priority::Urgent,
        ][priority.selected() as usize];
        let due_text = due.text().trim().to_string();
        edited.due_date = if due_text.is_empty() {
            None
        } else {
            Some(due_text)
        };
        edited.module_id = module_id;
        let buffer = notes.buffer();
        edited.notes = buffer
            .text(&buffer.start_iter(), &buffer.end_iter(), false)
            .to_string();
        if let Err(error_value) = this.store.update_task(edited) {
            show_error(&error, &error_value.to_string());
            return;
        }
        if !label_ids.is_empty()
            && let Err(error_value) = this.store.set_task_labels(created.id.clone(), label_ids)
        {
            show_error(&error, &error_value.to_string());
            return;
        }
        let _ = project_for_create;
        dialog_for_create.close();
        this.refresh();
        this.open_task(created.id);
    });
    dialog.present(Some(&window.window));
}

pub fn new_project(window: &Rc<Window>) {
    let (dialog, form) = dialog("New Project", 520, 480);
    form.append(&heading("New Project"));
    let name = gtk::Entry::new();
    name.set_placeholder_text(Some("Website, Book, Apartment Move…"));
    form.append(&labeled("Name", &name));
    let key = gtk::Entry::new();
    key.set_placeholder_text(Some("WEB (optional; made from the name)"));
    form.append(&labeled("Key", &key));
    let icon = gtk::Entry::new();
    icon.set_placeholder_text(Some("An emoji, or leave empty"));
    form.append(&labeled("Icon", &icon));
    let colors = [
        "indigo", "blue", "teal", "green", "orange", "pink", "purple", "red",
    ];
    let color = gtk::DropDown::from_strings(&colors);
    form.append(&labeled("Color", &color));
    let error = error_line();
    form.append(&error);
    let cancel = gtk::Button::with_label("Cancel");
    let (row, create) = buttons("Create Project", &cancel);
    form.append(&row);
    let dialog_for_cancel = dialog.clone();
    cancel.connect_clicked(move |_| {
        dialog_for_cancel.close();
    });
    let this = window.clone();
    let dialog_for_create = dialog.clone();
    create.connect_clicked(move |_| {
        let draft = NewProject {
            name: name.text().to_string(),
            key: key.text().to_string(),
            icon: icon.text().to_string(),
            color: colors[color.selected() as usize].to_string(),
            theme_colors: Vec::new(),
            theme_mode: ThemeMode::Auto,
            theme_intensity: 50,
            theme_grain: 0,
        };
        match this.store.create_project_from(draft) {
            Ok(project) => {
                dialog_for_create.close();
                this.select_project(project.id);
            }
            Err(value) => show_error(&error, &value.to_string()),
        }
    });
    dialog.present(Some(&window.window));
}

pub fn edit_project(window: &Rc<Window>, project: &Project) {
    let (dialog, form) = dialog("Project Settings", 520, 480);
    form.append(&heading(&project.name));
    let name = gtk::Entry::new();
    name.set_text(&project.name);
    form.append(&labeled("Name", &name));
    let key = gtk::Entry::new();
    key.set_text(&project.key);
    form.append(&labeled("Key", &key));
    let icon = gtk::Entry::new();
    icon.set_text(&project.icon);
    form.append(&labeled("Icon", &icon));
    let notes = gtk::TextView::new();
    notes.set_wrap_mode(gtk::WrapMode::WordChar);
    notes.buffer().set_text(&project.notes);
    let notes_scroller = gtk::ScrolledWindow::new();
    notes_scroller.set_min_content_height(120);
    notes_scroller.set_child(Some(&notes));
    form.append(&labeled("Description", &notes_scroller));
    let error = error_line();
    form.append(&error);
    let cancel = gtk::Button::with_label("Cancel");
    let (row, save) = buttons("Save", &cancel);
    form.append(&row);
    let dialog_for_cancel = dialog.clone();
    cancel.connect_clicked(move |_| {
        dialog_for_cancel.close();
    });
    let this = window.clone();
    let project = project.clone();
    let dialog_for_save = dialog.clone();
    save.connect_clicked(move |_| {
        let buffer = notes.buffer();
        let notes = buffer
            .text(&buffer.start_iter(), &buffer.end_iter(), false)
            .to_string();
        let edited = Project {
            name: name.text().to_string(),
            key: key.text().to_string(),
            icon: icon.text().to_string(),
            notes,
            ..project.clone()
        };
        match this.store.update_project(edited) {
            Ok(project) => {
                dialog_for_save.close();
                this.select_project(project.id);
            }
            Err(value) => show_error(&error, &value.to_string()),
        }
    });
    dialog.present(Some(&window.window));
}

pub fn new_lane(window: &Rc<Window>, project: &Project) {
    let (dialog, form) = dialog("New Lane", 420, 300);
    form.append(&heading("New Lane"));
    let name = gtk::Entry::new();
    name.set_placeholder_text(Some("Review, QA, Waiting…"));
    form.append(&labeled("Name", &name));
    let status = gtk::DropDown::from_strings(&["To Do", "In Progress", "Done"]);
    form.append(&labeled("Status", &status));
    let error = error_line();
    form.append(&error);
    let cancel = gtk::Button::with_label("Cancel");
    let (row, create) = buttons("Add Lane", &cancel);
    form.append(&row);
    let dialog_for_cancel = dialog.clone();
    cancel.connect_clicked(move |_| {
        dialog_for_cancel.close();
    });
    let this = window.clone();
    let project = project.clone();
    let dialog_for_create = dialog.clone();
    create.connect_clicked(move |_| {
        let status_value =
            [TaskStatus::Todo, TaskStatus::Doing, TaskStatus::Done][status.selected() as usize];
        match this
            .store
            .create_lane(project.id.clone(), name.text().to_string(), status_value)
        {
            Ok(_) => {
                dialog_for_create.close();
                this.refresh();
            }
            Err(value) => show_error(&error, &value.to_string()),
        }
    });
    dialog.present(Some(&window.window));
}

pub fn lanes_menu(window: &Rc<Window>, project: &Project, anchor: &gtk::Button) {
    let popover = gtk::Popover::new();
    popover.set_parent(anchor);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
    content.set_margin_top(6);
    content.set_margin_bottom(6);
    content.set_margin_start(6);
    content.set_margin_end(6);
    let add = gtk::Button::with_label("New Lane…");
    add.add_css_class("flat");
    add.set_halign(gtk::Align::Fill);
    let this = window.clone();
    let project_for_add = project.clone();
    let popover_for_add = popover.clone();
    add.connect_clicked(move |_| {
        popover_for_add.popdown();
        new_lane(&this, &project_for_add);
    });
    content.append(&add);
    let lanes = window.lanes(project);
    let board: Vec<_> = lanes
        .iter()
        .filter(|lane| lane.status != TaskStatus::Backlog)
        .cloned()
        .collect();
    for (index, lane) in board.iter().enumerate() {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let name = gtk::Label::new(Some(&lane.name));
        name.set_xalign(0.0);
        name.set_hexpand(true);
        row.append(&name);
        if index > 0 {
            let up = gtk::Button::from_icon_name("go-up-symbolic");
            up.add_css_class("flat");
            let this = window.clone();
            let lane_id = lane.id.clone();
            let popover = popover.clone();
            up.connect_clicked(move |_| {
                if let Err(error) = this.store.move_lane(lane_id.clone(), index as u32 - 1) {
                    this.show_error(&error.to_string());
                }
                popover.popdown();
                this.refresh();
            });
            row.append(&up);
        }
        if index + 1 < board.len() {
            let down = gtk::Button::from_icon_name("go-down-symbolic");
            down.add_css_class("flat");
            let this = window.clone();
            let lane_id = lane.id.clone();
            let popover = popover.clone();
            down.connect_clicked(move |_| {
                if let Err(error) = this.store.move_lane(lane_id.clone(), index as u32 + 1) {
                    this.show_error(&error.to_string());
                }
                popover.popdown();
                this.refresh();
            });
            row.append(&down);
        }
        let rename = gtk::Button::from_icon_name("document-edit-symbolic");
        rename.add_css_class("flat");
        let this = window.clone();
        let lane_for_rename = lane.clone();
        let popover_for_rename = popover.clone();
        rename.connect_clicked(move |_| {
            popover_for_rename.popdown();
            prompt_text(
                &this,
                "Rename Lane",
                "Name",
                &lane_for_rename.name,
                "Save",
                Box::new({
                    let this = this.clone();
                    let lane_id = lane_for_rename.id.clone();
                    move |name: String| {
                        if let Err(error) = this.store.rename_lane(lane_id.clone(), name) {
                            this.show_error(&error.to_string());
                        }
                        this.refresh();
                    }
                }),
            );
        });
        let delete = gtk::Button::from_icon_name("user-trash-symbolic");
        delete.add_css_class("flat");
        let this = window.clone();
        let project = project.clone();
        let lane_for_delete = lane.clone();
        let popover_for_delete = popover.clone();
        delete.connect_clicked(move |_| {
            popover_for_delete.popdown();
            delete_lane_dialog(&this, &project, &lane_for_delete);
        });
        row.append(&rename);
        row.append(&delete);
        content.append(&row);
    }
    popover.set_child(Some(&content));
    popover.popup();
}

fn delete_lane_dialog(window: &Rc<Window>, project: &Project, lane: &openboard_core::Lane) {
    let targets: Vec<_> = window
        .lanes(project)
        .into_iter()
        .filter(|candidate| candidate.id != lane.id)
        .collect();
    if targets.is_empty() {
        window.show_error("A project needs at least one lane for its tasks.");
        return;
    }
    let (dialog, form) = dialog("Delete Lane", 420, 280);
    form.append(&heading(&format!("Delete {}", lane.name)));
    let names: Vec<&str> = targets.iter().map(|lane| lane.name.as_str()).collect();
    let target = gtk::DropDown::from_strings(&names);
    form.append(&labeled("Move its tasks to", &target));
    let cancel = gtk::Button::with_label("Cancel");
    let (row, delete) = buttons("Delete Lane", &cancel);
    form.append(&row);
    let dialog_for_cancel = dialog.clone();
    cancel.connect_clicked(move |_| {
        dialog_for_cancel.close();
    });
    let this = window.clone();
    let lane_id = lane.id.clone();
    let targets = targets.clone();
    let dialog_for_delete = dialog.clone();
    delete.connect_clicked(move |_| {
        let target = targets[target.selected() as usize].clone();
        if let Err(error) = this.store.delete_lane(lane_id.clone(), target.id) {
            this.show_error(&error.to_string());
        }
        dialog_for_delete.close();
        this.refresh();
    });
    dialog.present(Some(&window.window));
}

pub fn filters(window: &Rc<Window>, project: &Project, anchor: &gtk::Button) {
    let popover = gtk::Popover::new();
    popover.set_parent(anchor);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
    content.set_margin_top(10);
    content.set_margin_bottom(10);
    content.set_margin_start(10);
    content.set_margin_end(10);
    let modules = window.modules(project);
    let labels = window.labels(project);
    let mut module_names = vec!["Any module".to_string()];
    module_names.extend(modules.iter().map(|module| module.name.clone()));
    let module =
        gtk::DropDown::from_strings(&module_names.iter().map(String::as_str).collect::<Vec<_>>());
    let mut label_names = vec!["Any label".to_string()];
    label_names.extend(labels.iter().map(|label| label.name.clone()));
    let label =
        gtk::DropDown::from_strings(&label_names.iter().map(String::as_str).collect::<Vec<_>>());
    if let Some(current) = window.filter_module.borrow().as_ref()
        && let Some(index) = modules.iter().position(|module| &module.id == current)
    {
        module.set_selected(index as u32 + 1);
    }
    if let Some(current) = window.filter_label.borrow().as_ref()
        && let Some(index) = labels.iter().position(|label| &label.id == current)
    {
        label.set_selected(index as u32 + 1);
    }
    content.append(&labeled("Module", &module));
    content.append(&labeled("Label", &label));
    let apply = gtk::Button::with_label("Apply");
    apply.add_css_class("suggested-action");
    content.append(&apply);
    let clear = gtk::Button::with_label("Clear filters");
    clear.add_css_class("flat");
    content.append(&clear);
    let this = window.clone();
    let modules_for_apply = modules.clone();
    let labels_for_apply = labels.clone();
    let popover_for_apply = popover.clone();
    apply.connect_clicked(move |_| {
        let selected = module.selected() as usize;
        *this.filter_module.borrow_mut() = if selected == 0 {
            None
        } else {
            modules_for_apply.get(selected - 1).map(|m| m.id.clone())
        };
        let selected = label.selected() as usize;
        *this.filter_label.borrow_mut() = if selected == 0 {
            None
        } else {
            labels_for_apply.get(selected - 1).map(|l| l.id.clone())
        };
        popover_for_apply.popdown();
        this.refresh_content();
    });
    let this = window.clone();
    let popover_for_clear = popover.clone();
    clear.connect_clicked(move |_| {
        *this.filter_module.borrow_mut() = None;
        *this.filter_label.borrow_mut() = None;
        popover_for_clear.popdown();
        this.refresh_content();
    });
    popover.set_child(Some(&content));
    popover.popup();
}

pub fn archived_tasks(window: &Rc<Window>, project: &Project) {
    let archived = window
        .store
        .archived_tasks(project.id.clone())
        .unwrap_or_default();
    let (dialog, form) = dialog("Archived Tasks", 560, 520);
    form.append(&heading("Archived Tasks"));
    if archived.is_empty() {
        let empty = gtk::Label::new(Some("Nothing archived in this project."));
        empty.add_css_class("dim-label");
        form.append(&empty);
    }
    for task in archived {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let id = gtk::Label::new(Some(&task.id));
        id.add_css_class("caption");
        id.add_css_class("dim-label");
        let title = gtk::Label::new(Some(&task.title));
        title.set_xalign(0.0);
        title.set_hexpand(true);
        let restore = gtk::Button::with_label("Restore");
        restore.add_css_class("flat");
        let this = window.clone();
        let task_id = task.id.clone();
        let dialog_for_restore = dialog.clone();
        restore.connect_clicked(move |_| {
            if let Err(error) = this.store.restore_task(task_id.clone()) {
                this.show_error(&error.to_string());
            }
            dialog_for_restore.close();
            this.refresh();
        });
        row.append(&id);
        row.append(&title);
        row.append(&restore);
        form.append(&row);
    }
    let close = gtk::Button::with_label("Close");
    close.set_halign(gtk::Align::End);
    let dialog_for_close = dialog.clone();
    close.connect_clicked(move |_| {
        dialog_for_close.close();
    });
    form.append(&close);
    dialog.present(Some(&window.window));
}

pub fn new_module(window: &Rc<Window>, project: &Project) {
    module_dialog(window, project, None);
}

pub fn edit_module(window: &Rc<Window>, module: &openboard_core::Module) {
    let Some(project) = window.project() else {
        return;
    };
    module_dialog(window, &project, Some(module.clone()));
}

fn module_dialog(window: &Rc<Window>, project: &Project, module: Option<openboard_core::Module>) {
    let title = if module.is_some() {
        "Edit Module"
    } else {
        "New Module"
    };
    let (dialog, form) = dialog(title, 460, 340);
    form.append(&heading(title));
    let name = gtk::Entry::new();
    let description = gtk::Entry::new();
    if let Some(module) = &module {
        name.set_text(&module.name);
        description.set_text(&module.description);
    }
    form.append(&labeled("Name", &name));
    form.append(&labeled("Description", &description));
    let error = error_line();
    form.append(&error);
    let cancel = gtk::Button::with_label("Cancel");
    let (row, save) = buttons("Save", &cancel);
    form.append(&row);
    let dialog_for_cancel = dialog.clone();
    cancel.connect_clicked(move |_| {
        dialog_for_cancel.close();
    });
    let this = window.clone();
    let project = project.clone();
    let dialog_for_save = dialog.clone();
    save.connect_clicked(move |_| {
        let result = match &module {
            Some(module) => this.store.update_module(openboard_core::Module {
                name: name.text().to_string(),
                description: description.text().to_string(),
                ..module.clone()
            }),
            None => this.store.create_module(
                project.id.clone(),
                name.text().to_string(),
                description.text().to_string(),
            ),
        };
        match result {
            Ok(_) => {
                dialog_for_save.close();
                this.refresh();
            }
            Err(value) => show_error(&error, &value.to_string()),
        }
    });
    dialog.present(Some(&window.window));
}

pub fn new_label(window: &Rc<Window>, project: &Project) {
    let (dialog, form) = dialog("New Label", 420, 300);
    form.append(&heading("New Label"));
    let name = gtk::Entry::new();
    form.append(&labeled("Name", &name));
    let colors = [
        "red", "orange", "yellow", "green", "teal", "blue", "purple", "pink",
    ];
    let color = gtk::DropDown::from_strings(&colors);
    form.append(&labeled("Color", &color));
    let error = error_line();
    form.append(&error);
    let cancel = gtk::Button::with_label("Cancel");
    let (row, create) = buttons("Add Label", &cancel);
    form.append(&row);
    let dialog_for_cancel = dialog.clone();
    cancel.connect_clicked(move |_| {
        dialog_for_cancel.close();
    });
    let this = window.clone();
    let project = project.clone();
    let dialog_for_create = dialog.clone();
    create.connect_clicked(move |_| {
        match this.store.create_label(
            project.id.clone(),
            name.text().to_string(),
            colors[color.selected() as usize].to_string(),
        ) {
            Ok(_) => {
                dialog_for_create.close();
                this.refresh();
            }
            Err(value) => show_error(&error, &value.to_string()),
        }
    });
    dialog.present(Some(&window.window));
}

pub fn search(window: &Rc<Window>) {
    search_with(window, None);
}

pub fn search_with(window: &Rc<Window>, query: Option<String>) {
    let dialog = adw::Dialog::new();
    dialog.set_title("Search");
    dialog.set_content_width(760);
    dialog.set_content_height(780);
    let root = gtk::Box::new(gtk::Orientation::Vertical, 8);
    root.set_margin_top(10);
    root.set_margin_bottom(10);
    root.set_margin_start(10);
    root.set_margin_end(10);
    let entry = gtk::SearchEntry::new();
    entry.set_placeholder_text(Some(
        "Search every project (titles, ids, notes, labels, modules)",
    ));
    root.append(&entry);
    let results = gtk::ListBox::new();
    results.add_css_class("boxed-list");
    results.set_selection_mode(gtk::SelectionMode::Single);
    let results_scroller = gtk::ScrolledWindow::new();
    results_scroller.set_vexpand(true);
    results_scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    results.set_margin_bottom(6);
    results_scroller.set_child(Some(&results));
    root.append(&results_scroller);
    let hint = gtk::Label::new(Some("Up/Down to select · Enter to open · Esc to close"));
    hint.add_css_class("caption");
    hint.add_css_class("dim-label");
    hint.set_xalign(0.0);
    root.append(&hint);
    dialog.set_child(Some(&root));

    let rebuild = {
        let this = window.clone();
        let results = results.clone();
        let entry = entry.clone();
        let dialog_for_rebuild = dialog.clone();
        move || {
            while let Some(child) = results.first_child() {
                results.remove(&child);
            }
            let query = entry.text().to_string();
            if query.trim().is_empty() {
                for (title, subtitle, action) in [
                    (
                        "New Task",
                        "Create a work item in the current project",
                        "win.new-task",
                    ),
                    ("New Project", "Start a new project", "win.new-project"),
                    (
                        "Settings",
                        "Appearance, repository, and sync",
                        "win.settings",
                    ),
                ] {
                    let row = command_row(title, subtitle, &this, action);
                    results.append(&row);
                }
                return;
            }
            let found = this.store.search(query.clone(), 40).unwrap_or_default();
            let mut count = 0;
            if !found.projects.is_empty() {
                results.append(&group_row("Projects"));
            }
            for project in found.projects {
                let this = this.clone();
                let dialog = dialog_for_rebuild.clone();
                let project_id = project.id.clone();
                let row = clickable_row(
                    &project.name,
                    &format!("Project · {}", project.key),
                    move || {
                        this.select_project(project_id.clone());
                        dialog.close();
                    },
                );
                results.append(&row);
                count += 1;
            }
            if !found.tasks.is_empty() {
                results.append(&group_row("Tasks"));
            }
            for task in found.tasks {
                let project = this
                    .store
                    .projects(true)
                    .unwrap_or_default()
                    .into_iter()
                    .find(|p| p.id == task.project_id);
                let project_name = project.map(|p| p.name).unwrap_or_default();
                let this = this.clone();
                let dialog = dialog_for_rebuild.clone();
                let project_id = task.project_id.clone();
                let task_id = task.id.clone();
                let row = clickable_row(
                    &task.title,
                    &format!("{} · {} · {}", task.id, project_name, board_status(&task)),
                    move || {
                        *this.project.borrow_mut() = Some(project_id.clone());
                        this.section.set(Section::Board);
                        this.open_task(task_id.clone());
                        this.refresh_content();
                        this.refresh_sidebar();
                        dialog.close();
                    },
                );
                results.append(&row);
                count += 1;
            }
            if !found.modules.is_empty() {
                results.append(&group_row("Modules"));
            }
            for module in found.modules {
                let this = this.clone();
                let dialog = dialog_for_rebuild.clone();
                let project_id = module.project_id.clone();
                let row = clickable_row(&module.name, &module.description, move || {
                    *this.project.borrow_mut() = Some(project_id.clone());
                    this.section.set(Section::Modules);
                    this.refresh();
                    dialog.close();
                });
                results.append(&row);
                count += 1;
            }
            if count == 0 {
                let row = action_row("No matches", "Try fewer words or a different spelling");
                row.set_activatable(false);
                results.append(&row);
            }
        }
    };
    let rebuild = Rc::new(rebuild);
    let rebuild_for_changed = rebuild.clone();
    entry.connect_search_changed(move |_| rebuild_for_changed());
    let rebuild_for_activate = rebuild.clone();
    let results_for_enter = results.clone();
    entry.connect_activate(move |_| {
        rebuild_for_activate();
        let mut row = results_for_enter.first_child();
        while let Some(widget) = row {
            if let Ok(row) = widget.clone().downcast::<gtk::ListBoxRow>()
                && let Some(child) = row.child()
                && let Ok(button) = child.downcast::<gtk::Button>()
            {
                button.emit_clicked();
                break;
            }
            row = widget.next_sibling();
        }
    });
    let dialog_for_escape = dialog.clone();
    let results_for_keys = results.clone();
    let key = gtk::EventControllerKey::new();
    key.connect_key_pressed(move |_, key, _, _| match key {
        gtk::gdk::Key::Escape => {
            dialog_for_escape.close();
            glib::Propagation::Stop
        }
        gtk::gdk::Key::Down => {
            let next = results_for_keys
                .selected_row()
                .map(|row| row.index() + 1)
                .unwrap_or(0);
            if let Some(row) = results_for_keys.row_at_index(next) {
                results_for_keys.select_row(Some(&row));
            }
            glib::Propagation::Stop
        }
        gtk::gdk::Key::Up => {
            let previous = results_for_keys
                .selected_row()
                .map(|row| row.index().saturating_sub(1))
                .unwrap_or(0);
            if let Some(row) = results_for_keys.row_at_index(previous) {
                results_for_keys.select_row(Some(&row));
            }
            glib::Propagation::Stop
        }
        _ => glib::Propagation::Proceed,
    });
    let entry_for_keys = entry.clone();
    entry_for_keys.add_controller(key);
    if let Some(query) = &query {
        entry.set_text(query);
    }
    rebuild();
    dialog.present(Some(&window.window));
    let entry_for_focus = entry.clone();
    glib::timeout_add_local_once(std::time::Duration::from_millis(60), move || {
        entry_for_focus.grab_focus();
    });
}

fn clickable_row(title: &str, subtitle: &str, callback: impl Fn() + 'static) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.set_activatable(true);
    let button = gtk::Button::new();
    button.add_css_class("flat");
    button.set_halign(gtk::Align::Fill);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 1);
    content.set_margin_top(6);
    content.set_margin_bottom(6);
    content.set_margin_start(10);
    content.set_margin_end(10);
    let name = gtk::Label::new(Some(title));
    name.set_xalign(0.0);
    name.add_css_class("heading");
    let description = gtk::Label::new(Some(subtitle));
    description.set_xalign(0.0);
    description.add_css_class("caption");
    description.add_css_class("dim-label");
    description.set_ellipsize(gtk::pango::EllipsizeMode::End);
    content.append(&name);
    content.append(&description);
    button.set_child(Some(&content));
    button.connect_clicked(move |_| callback());
    row.set_child(Some(&button));
    row
}

fn command_row(title: &str, subtitle: &str, window: &Rc<Window>, action: &str) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.set_activatable(true);
    let button = gtk::Button::new();
    button.add_css_class("flat");
    button.set_halign(gtk::Align::Fill);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 1);
    content.set_margin_top(6);
    content.set_margin_bottom(6);
    content.set_margin_start(10);
    content.set_margin_end(10);
    let name = gtk::Label::new(Some(title));
    name.set_xalign(0.0);
    name.add_css_class("heading");
    let description = gtk::Label::new(Some(subtitle));
    description.set_xalign(0.0);
    description.add_css_class("caption");
    description.add_css_class("dim-label");
    content.append(&name);
    content.append(&description);
    button.set_child(Some(&content));
    let action = action.to_string();
    let window = window.clone();
    button.connect_clicked(move |_| {
        gtk::gio::prelude::ActionGroupExt::activate_action(
            &window.window,
            &action,
            None::<&glib::Variant>,
        );
    });
    row.set_child(Some(&button));
    row
}

fn action_row(title: &str, subtitle: &str) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.set_activatable(true);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 1);
    content.set_margin_top(6);
    content.set_margin_bottom(6);
    content.set_margin_start(10);
    content.set_margin_end(10);
    let name = gtk::Label::new(Some(title));
    name.set_xalign(0.0);
    name.add_css_class("heading");
    let description = gtk::Label::new(Some(subtitle));
    description.set_xalign(0.0);
    description.add_css_class("caption");
    description.add_css_class("dim-label");
    description.set_ellipsize(gtk::pango::EllipsizeMode::End);
    content.append(&name);
    content.append(&description);
    row.set_child(Some(&content));
    row
}

fn group_row(title: &str) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.set_activatable(false);
    row.set_selectable(false);
    let label = gtk::Label::new(Some(title));
    label.set_xalign(0.0);
    label.add_css_class("caption");
    label.add_css_class("dim-label");
    label.set_margin_top(8);
    label.set_margin_bottom(2);
    label.set_margin_start(6);
    row.set_child(Some(&label));
    row
}

fn board_status(task: &TaskItem) -> String {
    match task.status {
        TaskStatus::Backlog => "Backlog",
        TaskStatus::Todo => "To Do",
        TaskStatus::Doing => "In Progress",
        TaskStatus::Done => "Done",
    }
    .to_string()
}

pub fn settings(window: &Rc<Window>) {
    let prefs = adw::PreferencesWindow::new();
    prefs.set_title(Some("Settings"));
    prefs.set_default_size(1440, 900);
    prefs.set_transient_for(Some(&window.window));
    prefs.set_modal(false);

    let appearance = adw::PreferencesPage::new();
    appearance.set_title("Appearance");
    let appearance_group = adw::PreferencesGroup::new();
    appearance_group.set_title("Appearance");
    let schemes = gtk::StringList::new(&["System", "Light", "Dark"]);
    let scheme_row = adw::ComboRow::new();
    scheme_row.set_title("Color scheme");
    scheme_row.set_model(Some(&schemes));
    scheme_row.set_selected(match window.config.borrow().appearance.as_str() {
        "light" => 1,
        "dark" => 2,
        _ => 0,
    });
    let this = window.clone();
    scheme_row.connect_selected_notify(move |row| {
        let scheme = match row.selected() {
            1 => "light",
            2 => "dark",
            _ => "system",
        };
        {
            let mut config = this.config.borrow_mut();
            config.appearance = scheme.to_string();
            let _ = config.save();
        }
        apply_appearance(&this);
    });
    appearance_group.add(&scheme_row);
    let density_row = adw::ActionRow::new();
    density_row.set_title("Card density");
    let density = gtk::DropDown::from_strings(&["Comfortable", "Compact"]);
    density.set_selected(if window.config.borrow().density == "compact" {
        1
    } else {
        0
    });
    density.set_valign(gtk::Align::Center);
    density_row.add_suffix(&density);
    let this = window.clone();
    density.connect_selected_notify(move |row| {
        let density = if row.selected() == 1 {
            "compact"
        } else {
            "comfortable"
        };
        {
            let mut config = this.config.borrow_mut();
            config.density = density.to_string();
            let _ = config.save();
        }
        apply_density(&this);
    });
    appearance_group.add(&density_row);
    appearance.add(&appearance_group);
    prefs.add(&appearance);

    let repo = adw::PreferencesPage::new();
    repo.set_title("Repository & Sync");
    let repo_group = adw::PreferencesGroup::new();
    repo_group.set_title("Repository & Sync");
    let path_row = adw::ActionRow::new();
    path_row.set_title("Repository");
    path_row.set_subtitle(&window.store.repo_path());
    repo_group.add(&path_row);
    let status = window.store.sync_status();
    let status_row = adw::ActionRow::new();
    status_row.set_title("Sync state");
    status_row.set_subtitle(&status_text(&status.state));
    repo_group.add(&status_row);
    let remote_row = adw::EntryRow::new();
    remote_row.set_title("Remote (optional)");
    remote_row.set_text(&window.config.borrow().remote);
    repo_group.add(&remote_row);
    let branch_row = adw::EntryRow::new();
    branch_row.set_title("Branch (optional)");
    branch_row.set_text(&window.config.borrow().branch);
    repo_group.add(&branch_row);
    let poll = adw::SpinRow::with_range(1.0, 3600.0, 1.0);
    poll.set_title("Poll every");
    poll.set_subtitle("seconds");
    poll.set_value(window.config.borrow().poll_seconds as f64);
    repo_group.add(&poll);
    let apply = gtk::Button::with_label("Apply sync settings");
    apply.add_css_class("pill");
    let this = window.clone();
    let remote = remote_row.clone();
    let branch = branch_row.clone();
    let poll_for_apply = poll.clone();
    apply.connect_clicked(move |_| {
        let (remote_text, branch_text, seconds) = {
            let mut config = this.config.borrow_mut();
            config.remote = remote.text().to_string();
            config.branch = branch.text().to_string();
            config.poll_seconds = poll_for_apply.value() as u64;
            let _ = config.save();
            (
                config.remote.clone(),
                config.branch.clone(),
                config.poll_seconds as u32,
            )
        };
        this.store
            .configure_sync(Some(remote_text), Some(branch_text), seconds);
        this.refresh_sync();
    });
    let sync_now = gtk::Button::with_label("Sync Now");
    sync_now.add_css_class("pill");
    sync_now.add_css_class("suggested-action");
    let this = window.clone();
    sync_now.connect_clicked(move |_| this.sync_in_background());
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.append(&apply);
    buttons.append(&sync_now);
    let button_row = adw::ActionRow::new();
    button_row.set_title("Run sync");
    button_row.add_suffix(&buttons);
    repo_group.add(&button_row);

    let open = gtk::Button::with_label("Open…");
    let create = gtk::Button::with_label("Create…");
    let clone = gtk::Button::with_label("Clone…");
    let repo_buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    repo_buttons.append(&open);
    repo_buttons.append(&create);
    repo_buttons.append(&clone);
    let switch_row = adw::ActionRow::new();
    switch_row.set_title("Switch repository");
    switch_row.set_subtitle("Create, clone, or open another repository");
    switch_row.add_suffix(&repo_buttons);
    repo_group.add(&switch_row);
    let this = window.clone();
    open.connect_clicked(move |_| choose_repo(&this, RepoAction::Open));
    let this = window.clone();
    create.connect_clicked(move |_| choose_repo(&this, RepoAction::Create));
    let this = window.clone();
    clone.connect_clicked(move |_| choose_repo(&this, RepoAction::Clone));

    repo.add(&repo_group);
    prefs.add(&repo);

    // The preferences window updates its own status.
    let status_for_timer = status_row.clone();
    let store = window.store.clone();
    glib::timeout_add_seconds_local(1, move || {
        let status = store.sync_status();
        status_for_timer.set_subtitle(&status_text(&status.state));
        glib::ControlFlow::Continue
    });
    prefs.present();
}

pub fn apply_appearance(window: &Rc<Window>) {
    let manager = adw::StyleManager::default();
    match window.config.borrow().appearance.as_str() {
        "light" => manager.set_color_scheme(adw::ColorScheme::ForceLight),
        "dark" => manager.set_color_scheme(adw::ColorScheme::ForceDark),
        _ => manager.set_color_scheme(adw::ColorScheme::Default),
    }
}

pub fn apply_density(window: &Rc<Window>) {
    if window.config.borrow().density == "compact" {
        window.window.add_css_class("compact");
    } else {
        window.window.remove_css_class("compact");
    }
}

fn status_text(state: &SyncState) -> String {
    match state {
        SyncState::Local => "Local only: no remote",
        SyncState::Syncing => "Syncing…",
        SyncState::Synced => "Synced",
        SyncState::Pending => "Local changes pending",
        SyncState::Offline => "Offline: changes are safe locally",
        SyncState::Error => "Needs attention",
    }
    .into()
}

#[derive(Clone, Copy)]
enum RepoAction {
    Open,
    Create,
    Clone,
}

fn choose_repo(window: &Rc<Window>, action: RepoAction) {
    match action {
        RepoAction::Open => {
            let dialog = gtk::FileDialog::new();
            dialog.set_title("Open an OpenBoard repository");
            let this = window.clone();
            dialog.select_folder(
                Some(&window.window),
                None::<&gio::Cancellable>,
                move |result| {
                    let Ok(folder) = result else { return };
                    let Some(path) = folder.path() else { return };
                    match ProjectStore::open(path.to_string_lossy().into_owned()) {
                        Ok(store) => reopen(&this, store),
                        Err(error) => this.show_error(&error.to_string()),
                    }
                },
            );
        }
        RepoAction::Create => {
            let (dialog, form) = dialog("Create Repository", 520, 360);
            form.append(&heading("Create a repository"));
            let location = gtk::Entry::new();
            location.set_text(&Config::suggested_repo());
            form.append(&labeled("Folder", &location));
            let remote = gtk::Entry::new();
            form.append(&labeled("Remote (optional)", &remote));
            let branch = gtk::Entry::new();
            branch.set_placeholder_text(Some("main"));
            form.append(&labeled("Branch (optional)", &branch));
            let error = error_line();
            form.append(&error);
            let cancel = gtk::Button::with_label("Cancel");
            let (row, create) = buttons("Create", &cancel);
            form.append(&row);
            let dialog_for_cancel = dialog.clone();
            cancel.connect_clicked(move |_| {
                dialog_for_cancel.close();
            });
            let this = window.clone();
            let dialog_for_create = dialog.clone();
            create.connect_clicked(move |_| {
                let remote_value = remote.text().trim().to_string();
                let branch_value = branch.text().trim().to_string();
                match ProjectStore::create(
                    location.text().trim().to_string(),
                    if remote_value.is_empty() {
                        None
                    } else {
                        Some(remote_value.clone())
                    },
                    if branch_value.is_empty() {
                        None
                    } else {
                        Some(branch_value.clone())
                    },
                ) {
                    Ok(store) => {
                        let mut config = this.config.borrow_mut();
                        config.repo = Some(location.text().trim().to_string());
                        config.remote = remote_value;
                        config.branch = branch_value;
                        let _ = config.save();
                        drop(config);
                        dialog_for_create.close();
                        reopen(&this, store);
                    }
                    Err(value) => show_error(&error, &value.to_string()),
                }
            });
            dialog.present(Some(&window.window));
        }
        RepoAction::Clone => {
            let (dialog, form) = dialog("Clone Repository", 520, 380);
            form.append(&heading("Clone a repository"));
            let url = gtk::Entry::new();
            url.set_placeholder_text(Some("https://… or git@…"));
            form.append(&labeled("URL", &url));
            let destination = gtk::Entry::new();
            destination.set_text(&Config::suggested_repo());
            form.append(&labeled("Folder", &destination));
            let branch = gtk::Entry::new();
            form.append(&labeled("Branch (optional)", &branch));
            let error = error_line();
            form.append(&error);
            let cancel = gtk::Button::with_label("Cancel");
            let (row, clone) = buttons("Clone", &cancel);
            form.append(&row);
            let dialog_for_cancel = dialog.clone();
            cancel.connect_clicked(move |_| {
                dialog_for_cancel.close();
            });
            let this = window.clone();
            let dialog_for_clone = dialog.clone();
            clone.connect_clicked(move |_| {
                let branch_value = branch.text().trim().to_string();
                match ProjectStore::clone(
                    destination.text().trim().to_string(),
                    url.text().trim().to_string(),
                    if branch_value.is_empty() {
                        None
                    } else {
                        Some(branch_value.clone())
                    },
                ) {
                    Ok(store) => {
                        let mut config = this.config.borrow_mut();
                        config.repo = Some(destination.text().trim().to_string());
                        config.remote = url.text().trim().to_string();
                        config.branch = branch_value;
                        let _ = config.save();
                        drop(config);
                        dialog_for_clone.close();
                        reopen(&this, store);
                    }
                    Err(value) => show_error(&error, &value.to_string()),
                }
            });
            dialog.present(Some(&window.window));
        }
    }
}

fn reopen(old: &Rc<Window>, store: Arc<ProjectStore>) {
    let config = old.config.borrow().clone();
    let config_for_new = config.clone();
    let _ = config.save();
    let app = old.app.clone();
    let new = Window::open(&app, store, config_for_new, None);
    let _ = new;
    old.window.close();
}

pub fn import_json(window: &Rc<Window>) {
    let dialog = gtk::FileDialog::new();
    dialog.set_title("Import an OpenBoard JSON export");
    let this = window.clone();
    dialog.open(Some(&window.window), None::<&gio::Cancellable>, move |result| {
        let Ok(file) = result else { return };
        let Some(path) = file.path() else { return };
        let json = match std::fs::read_to_string(&path) {
            Ok(json) => json,
            Err(error) => {
                this.show_error(&format!("Could not read {}: {error}", path.display()));
                return;
            }
        };
        let alert = adw::AlertDialog::new(
            Some("Import this file?"),
            Some("Merge adds and updates its projects and tasks. Replace deletes everything first."),
        );
        alert.add_response("cancel", "Cancel");
        alert.add_response("merge", "Merge");
        alert.add_response("replace", "Replace All");
        alert.set_response_appearance("replace", adw::ResponseAppearance::Destructive);
        alert.set_default_response(Some("merge"));
        let this_for_import = this.clone();
        let json_merge = json.clone();
        alert.connect_response(None, move |_, response| {
            let mode = match response {
                "merge" => Some(ImportMode::Merge),
                "replace" => Some(ImportMode::Replace),
                _ => None,
            };
            let Some(mode) = mode else { return };
            match this_for_import.store.import_json(json_merge.clone(), mode) {
                Ok(summary) => {
                    this_for_import.refresh();
                    let done = adw::AlertDialog::new(
                        Some("Import complete"),
                        Some(&format!("Imported {} projects and {} tasks.", summary.projects, summary.tasks)),
                    );
                    done.add_response("close", "Close");
                    done.present(Some(&this_for_import.window));
                }
                Err(error) => this_for_import.show_error(&error.to_string()),
            }
        });
        alert.present(Some(&this.window));
    });
}

pub fn export_json(window: &Rc<Window>) {
    let json = match window.store.export_json() {
        Ok(json) => json,
        Err(error) => {
            window.show_error(&error.to_string());
            return;
        }
    };
    let dialog = gtk::FileDialog::new();
    dialog.set_title("Export OpenBoard");
    dialog.set_initial_name(Some("OpenBoard Export.json"));
    let this = window.clone();
    dialog.save(
        Some(&window.window),
        None::<&gio::Cancellable>,
        move |result| {
            let Ok(file) = result else { return };
            let Some(path) = file.path() else { return };
            if let Err(error) = std::fs::write(&path, json) {
                this.show_error(&format!("Could not write {}: {error}", path.display()));
            }
        },
    );
}

pub fn prompt_text(
    window: &Rc<Window>,
    title: &str,
    field: &str,
    value: &str,
    submit: &str,
    callback: Box<dyn Fn(String)>,
) {
    let (dialog, form) = dialog(title, 380, 240);
    form.append(&heading(title));
    let entry = gtk::Entry::new();
    entry.set_text(value);
    form.append(&labeled(field, &entry));
    let cancel = gtk::Button::with_label("Cancel");
    let (row, save) = buttons(submit, &cancel);
    form.append(&row);
    let dialog_for_cancel = dialog.clone();
    cancel.connect_clicked(move |_| {
        dialog_for_cancel.close();
    });
    let dialog_for_save = dialog.clone();
    let callback = Rc::new(callback);
    let callback_for_save = callback.clone();
    let entry_for_save = entry.clone();
    save.connect_clicked(move |_| {
        callback_for_save(entry_for_save.text().to_string());
        dialog_for_save.close();
    });
    let _ = window;
    entry.connect_activate({
        let dialog = dialog.clone();
        let callback = callback.clone();
        move |entry| {
            callback(entry.text().to_string());
            dialog.close();
        }
    });
    dialog.present(Some(&window.window));
    entry.grab_focus();
}

//! The board and its list view. Backlog is always first; cards drag between lanes and reorder in
//! place, persisting lane and order together through the core. Every drag also has a menu
//! alternative so a pointer is never the only route.

use std::cell::Cell;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

use openboard_core::{Lane, Priority, Project, TaskItem, TaskKind};

use crate::dialogs;
use crate::window::{Section, Window};

const LANE_WIDTH: i32 = 220;

pub fn build(window: &Rc<Window>, project: &Project) -> gtk::Widget {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&toolbar(window, project));

    if let Some(module) = window.filter_module.borrow().clone()
        && let Some(name) = window
            .modules(project)
            .into_iter()
            .find(|m| m.id == module)
            .map(|m| m.name)
    {
        root.append(&filter_chip(window, &format!("Module: {name}")));
    }
    if let Some(label) = window.filter_label.borrow().clone()
        && let Some(name) = window
            .labels(project)
            .into_iter()
            .find(|l| l.id == label)
            .map(|l| l.name)
    {
        root.append(&filter_chip(window, &format!("Label: {name}")));
    }

    let page: gtk::Widget = if window.list_mode.get() {
        list_view(window, project)
    } else {
        board_view(window, project)
    };
    page.set_vexpand(true);
    root.append(&page);
    root.upcast()
}

fn toolbar(window: &Rc<Window>, project: &Project) -> gtk::Widget {
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    bar.set_margin_top(10);
    bar.set_margin_bottom(8);
    bar.set_margin_start(16);
    bar.set_margin_end(16);

    let board = gtk::ToggleButton::with_label("Board");
    board.set_icon_name("view-columns-symbolic");
    let list = gtk::ToggleButton::with_label("List");
    list.set_icon_name("view-list-symbolic");
    list.set_group(Some(&board));
    if window.list_mode.get() {
        list.set_active(true);
    } else {
        board.set_active(true);
    }
    let this = window.clone();
    board.connect_toggled(move |button| {
        if button.is_active() && this.list_mode.get() {
            this.list_mode.set(false);
            this.refresh_content();
        }
    });
    let this = window.clone();
    list.connect_toggled(move |button| {
        if button.is_active() && !this.list_mode.get() {
            this.list_mode.set(true);
            this.refresh_content();
        }
    });
    let search = gtk::Button::from_icon_name("system-search-symbolic");
    search.set_tooltip_text(Some("Search every project (Ctrl+K)"));
    let this = window.clone();
    search.connect_clicked(move |_| dialogs::search(&this));
    let filters = gtk::Button::from_icon_name("view-filter-symbolic");
    filters.set_tooltip_text(Some("Filter by module or label"));
    let this = window.clone();
    let project_filters = project.clone();
    filters.connect_clicked(move |button| dialogs::filters(&this, &project_filters, button));

    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);

    let new_task = gtk::Button::with_label("New Task");
    new_task.add_css_class("suggested-action");
    new_task.add_css_class("pill");
    let this = window.clone();
    new_task.connect_clicked(move |_| dialogs::new_task(&this, None));

    let new_lane = gtk::Button::from_icon_name("view-more-symbolic");
    new_lane.set_tooltip_text(Some("Lanes: add, rename, move, or delete"));
    let this = window.clone();
    let project_lanes = project.clone();
    new_lane.connect_clicked(move |button| dialogs::lanes_menu(&this, &project_lanes, button));

    let archived = gtk::Button::from_icon_name("archive-symbolic");
    archived.set_tooltip_text(Some("Archived tasks"));
    let this = window.clone();
    let project_archive = project.clone();
    archived.connect_clicked(move |_| dialogs::archived_tasks(&this, &project_archive));

    bar.append(&board);
    bar.append(&list);
    bar.append(&search);
    bar.append(&filters);
    bar.append(&spacer);
    bar.append(&new_lane);
    bar.append(&archived);
    bar.append(&new_task);
    bar.upcast()
}

fn filter_chip(window: &Rc<Window>, text: &str) -> gtk::Widget {
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    bar.set_margin_start(16);
    bar.set_margin_end(16);
    bar.set_margin_bottom(6);
    let chip = gtk::Label::new(Some(text));
    chip.add_css_class("filter-chip");
    let clear = gtk::Button::with_label("Clear");
    clear.add_css_class("flat");
    let this = window.clone();
    clear.connect_clicked(move |_| {
        *this.filter_module.borrow_mut() = None;
        *this.filter_label.borrow_mut() = None;
        this.refresh_content();
    });
    bar.append(&chip);
    bar.append(&clear);
    bar.upcast()
}

fn board_view(window: &Rc<Window>, project: &Project) -> gtk::Widget {
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
    scroller.set_vexpand(true);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.set_margin_top(4);
    row.set_margin_bottom(16);
    row.set_margin_start(12);
    row.set_margin_end(12);
    let lanes = window.lanes(project);
    let tasks = window.visible_tasks(project);
    for lane in &lanes {
        row.append(&lane_column(window, project, lane, &lanes, &tasks));
    }
    scroller.set_child(Some(&row));
    scroller.upcast()
}

fn lane_column(
    window: &Rc<Window>,
    project: &Project,
    lane: &Lane,
    lanes: &[Lane],
    tasks: &[TaskItem],
) -> gtk::Widget {
    let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
    column.set_size_request(LANE_WIDTH, -1);
    column.set_hexpand(false);
    column.add_css_class("lane-column");

    let header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    header.set_margin_top(10);
    header.set_margin_bottom(6);
    header.set_margin_start(12);
    header.set_margin_end(8);
    let name = gtk::Label::new(Some(&lane.name));
    name.add_css_class("heading");
    name.set_xalign(0.0);
    let count = tasks.iter().filter(|task| task.lane_id == lane.id).count();
    let count_label = gtk::Label::new(Some(&count.to_string()));
    count_label.add_css_class("dim-label");
    count_label.add_css_class("caption");
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    let add = gtk::Button::from_icon_name("list-add-symbolic");
    add.add_css_class("flat");
    add.set_tooltip_text(Some(&format!("New task in {}", lane.name)));
    let this = window.clone();
    let lane_add = lane.id.clone();
    add.connect_clicked(move |_| dialogs::new_task(&this, Some(lane_add.clone())));
    header.append(&name);
    header.append(&count_label);
    header.append(&spacer);
    header.append(&add);
    column.append(&header);

    let card_list = gtk::Box::new(gtk::Orientation::Vertical, 6);
    card_list.set_margin_start(8);
    card_list.set_margin_end(8);
    card_list.set_margin_bottom(10);
    card_list.add_css_class("lane-cards");

    let placeholder = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    placeholder.set_size_request(-1, 3);
    placeholder.add_css_class("drop-placeholder");
    placeholder.set_visible(false);
    let drop_index = Rc::new(Cell::new(0usize));

    let lane_tasks: Vec<TaskItem> = tasks
        .iter()
        .filter(|task| task.lane_id == lane.id)
        .cloned()
        .collect();
    if lane_tasks.is_empty() {
        let empty = gtk::Label::new(Some("Drop work here"));
        empty.add_css_class("dim-label");
        empty.add_css_class("lane-empty");
        empty.set_margin_top(18);
        empty.set_margin_bottom(18);
        card_list.append(&empty);
    }
    for task in &lane_tasks {
        card_list.append(&card(window, project, task, lanes));
    }

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_vexpand(true);
    scroller.set_child(Some(&card_list));

    let target = gtk::DropTarget::new(glib::types::Type::STRING, gtk::gdk::DragAction::MOVE);
    let this = window.clone();
    let project_id = project.id.clone();
    let lane_id = lane.id.clone();
    let list = card_list.clone();
    let placeholder_for_accept = placeholder.clone();
    target.connect_accept(move |_, _| {
        column_add_class(&list, "drop-hover");
        placeholder_for_accept.set_visible(true);
        true
    });
    let list_for_motion = card_list.clone();
    let placeholder_for_motion = placeholder.clone();
    let drop_index_for_motion = drop_index.clone();
    let column_for_motion = column.clone();
    target.connect_motion(move |_, _x, y| {
        column_add_class(&column_for_motion, "drop-hover");
        placeholder_for_motion.set_visible(true);
        let index = insertion_index(&list_for_motion, &placeholder_for_motion, y);
        drop_index_for_motion.set(index);
        position_placeholder(&list_for_motion, &placeholder_for_motion, index);
        gtk::gdk::DragAction::MOVE
    });
    let placeholder_for_leave = placeholder.clone();
    let column_for_leave = column.clone();
    target.connect_leave(move |_| {
        column_remove_class(&column_for_leave, "drop-hover");
        placeholder_for_leave.set_visible(false);
    });
    let this_for_drop = this.clone();
    let placeholder_for_drop = placeholder.clone();
    let column_for_drop = column.clone();
    target.connect_drop(move |_, value, _x, _y| {
        column_remove_class(&column_for_drop, "drop-hover");
        placeholder_for_drop.set_visible(false);
        let Ok(id) = value.get::<String>() else {
            return false;
        };
        let index = drop_index.get() as u32;
        if let Err(error) = this_for_drop.store.move_task(id, lane_id.clone(), index) {
            this_for_drop.show_error(&error.to_string());
            return false;
        }
        this_for_drop.dragging.set(false);
        this_for_drop.refresh();
        let _ = project_id;
        true
    });
    card_list.add_controller(target);

    column.append(&scroller);
    column.append(&placeholder);
    column.upcast()
}

fn column_add_class(widget: &impl IsA<gtk::Widget>, class: &str) {
    widget.as_ref().add_css_class(class);
}

fn column_remove_class(widget: &impl IsA<gtk::Widget>, class: &str) {
    widget.as_ref().remove_css_class(class);
}

fn insertion_index(list: &gtk::Box, placeholder: &gtk::Box, y: f64) -> usize {
    let mut index = 0;
    let mut child = list.first_child();
    while let Some(widget) = child {
        if widget != *placeholder
            && let Ok(card) = widget.clone().downcast::<gtk::Widget>()
        {
            let allocation = card.allocation();
            if y > (allocation.y() + allocation.height() / 2) as f64 {
                index += 1;
            }
        }
        child = widget.next_sibling();
    }
    index
}

fn position_placeholder(list: &gtk::Box, placeholder: &gtk::Box, index: usize) {
    if placeholder.parent().is_some() {
        placeholder.unparent();
    }
    let children: Vec<gtk::Widget> = {
        let mut children = Vec::new();
        let mut child = list.first_child();
        while let Some(widget) = child {
            if widget != *placeholder {
                children.push(widget.clone());
            }
            child = widget.next_sibling();
        }
        children
    };
    if children.is_empty() {
        list.append(placeholder);
        return;
    }
    if index >= children.len() {
        list.append(placeholder);
    } else {
        list.insert_child_after(placeholder, Some(&children[index.saturating_sub(1)]));
    }
}

fn card(window: &Rc<Window>, project: &Project, task: &TaskItem, lanes: &[Lane]) -> gtk::Widget {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
    card.add_css_class("task-card");
    card.set_can_focus(true);
    card.set_focusable(true);
    if window.task.borrow().as_deref() == Some(task.id.as_str()) {
        card.add_css_class("selected-card");
    }
    window
        .task_rows
        .borrow_mut()
        .push((task.id.clone(), card.clone().upcast()));

    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let id = gtk::Label::new(Some(&task.id));
    id.add_css_class("caption");
    id.add_css_class("monospace");
    id.add_css_class("dim-label");
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    let menu = gtk::MenuButton::new();
    menu.set_icon_name("view-more-symbolic");
    menu.add_css_class("flat");
    menu.set_tooltip_text(Some("Task actions"));
    menu.set_popover(Some(&task_menu(window, project, task, lanes)));
    top.append(&id);
    top.append(&spacer);
    top.append(&menu);
    card.append(&top);

    let title = gtk::Label::new(Some(&task.title));
    title.set_xalign(0.0);
    title.set_wrap(true);
    title.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    title.add_css_class("task-title");
    card.append(&title);

    let chips = gtk::FlowBox::new();
    chips.set_selection_mode(gtk::SelectionMode::None);
    chips.set_max_children_per_line(6);
    chips.set_min_children_per_line(1);
    chips.set_column_spacing(4);
    chips.set_row_spacing(4);
    chips.set_halign(gtk::Align::Start);
    chips.insert(&chip(kind_label(task.kind), "type-chip"), -1);
    if task.priority != Priority::NoPriority {
        chips.insert(
            &chip(
                priority_label(task.priority),
                &format!("priority-{}", priority_key(task.priority)),
            ),
            -1,
        );
    }
    for label_id in task.label_ids.iter().take(3) {
        if let Some(label) = window
            .labels(project)
            .into_iter()
            .find(|label| &label.id == label_id)
        {
            let dot = gtk::Label::new(Some("●"));
            dot.add_css_class(&format!("token-{}", label.color));
            let label_chip = gtk::Box::new(gtk::Orientation::Horizontal, 3);
            label_chip.add_css_class("chip");
            label_chip.append(&dot);
            label_chip.append(&gtk::Label::new(Some(&label.name)));
            chips.insert(&label_chip, -1);
        }
    }
    if let Some(module_id) = &task.module_id
        && let Some(module) = window
            .modules(project)
            .into_iter()
            .find(|module| &module.id == module_id)
    {
        chips.insert(&chip(&module.name, "module-chip"), -1);
    }
    if let Some(due) = &task.due_date {
        chips.insert(
            &chip(
                due,
                if due < &crate::window::today() {
                    "due-overdue"
                } else {
                    "due-chip"
                },
            ),
            -1,
        );
    }
    card.append(&chips);

    let gesture = gtk::GestureClick::new();
    gesture.set_button(1);
    let this = window.clone();
    let task_id = task.id.clone();
    let project_id = project.id.clone();
    gesture.connect_released(move |_, _, _, _| {
        if this.project.borrow().as_deref() != Some(project_id.as_str()) {
            *this.project.borrow_mut() = Some(project_id.clone());
        }
        this.section.set(Section::Board);
        this.open_task(task_id.clone());
    });
    card.add_controller(gesture);

    let source = gtk::DragSource::new();
    source.set_actions(gtk::gdk::DragAction::MOVE);
    let drag_id = task.id.clone();
    let this = window.clone();
    source.connect_prepare(move |_, _, _| {
        this.dragging.set(true);
        Some(gtk::gdk::ContentProvider::for_value(&drag_id.to_value()))
    });
    let this = window.clone();
    source.connect_drag_end(move |_, _, _| this.dragging.set(false));
    card.add_controller(source);

    card.upcast()
}

fn task_menu(
    window: &Rc<Window>,
    _project: &Project,
    task: &TaskItem,
    lanes: &[Lane],
) -> gtk::Popover {
    let popover = gtk::Popover::new();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
    content.set_margin_top(6);
    content.set_margin_bottom(6);
    content.set_margin_start(6);
    content.set_margin_end(6);
    let open = gtk::Button::with_label("Open");
    open.add_css_class("flat");
    open.set_halign(gtk::Align::Fill);
    let this = window.clone();
    let task_id = task.id.clone();
    open.connect_clicked(move |_| {
        this.open_task(task_id.clone());
    });
    content.append(&open);

    let move_header = gtk::Label::new(Some("Move to lane"));
    move_header.add_css_class("caption");
    move_header.add_css_class("dim-label");
    move_header.set_xalign(0.0);
    move_header.set_margin_top(6);
    content.append(&move_header);
    for lane in lanes.iter().filter(|lane| lane.id != task.lane_id) {
        let button = gtk::Button::with_label(&lane.name);
        button.add_css_class("flat");
        button.set_halign(gtk::Align::Fill);
        let this = window.clone();
        let task_id = task.id.clone();
        let lane_id = lane.id.clone();
        let popover_for_close = popover.clone();
        button.connect_clicked(move |_| {
            if let Err(error) = this.store.move_task(task_id.clone(), lane_id.clone(), 0) {
                this.show_error(&error.to_string());
            }
            popover_for_close.popdown();
            this.refresh();
        });
        content.append(&button);
    }

    let archive = gtk::Button::with_label(if task.archived_at.is_some() {
        "Restore"
    } else {
        "Archive"
    });
    archive.add_css_class("flat");
    archive.set_halign(gtk::Align::Fill);
    let this = window.clone();
    let task_id = task.id.clone();
    let was_archived = task.archived_at.is_some();
    let popover_for_archive = popover.clone();
    archive.connect_clicked(move |_| {
        let result = if was_archived {
            this.store.restore_task(task_id.clone())
        } else {
            this.store.archive_task(task_id.clone())
        };
        if let Err(error) = result {
            this.show_error(&error.to_string());
        }
        popover_for_archive.popdown();
        this.close_inspector();
        this.refresh();
    });
    content.append(&archive);
    popover.set_child(Some(&content));
    popover
}

fn chip(text: &str, class: &str) -> gtk::Widget {
    let chip = gtk::Label::new(Some(text));
    chip.add_css_class("chip");
    chip.add_css_class(class);
    chip.set_ellipsize(gtk::pango::EllipsizeMode::End);
    chip.upcast()
}

pub fn kind_label(kind: TaskKind) -> &'static str {
    match kind {
        TaskKind::Task => "Task",
        TaskKind::Bug => "Bug",
        TaskKind::Feature => "Feature",
        TaskKind::Improvement => "Improvement",
    }
}

pub fn priority_key(priority: Priority) -> &'static str {
    match priority {
        Priority::NoPriority => "none",
        Priority::Low => "low",
        Priority::Medium => "medium",
        Priority::High => "high",
        Priority::Urgent => "urgent",
    }
}

pub fn priority_label(priority: Priority) -> &'static str {
    match priority {
        Priority::NoPriority => "No priority",
        Priority::Low => "Low",
        Priority::Medium => "Medium",
        Priority::High => "High",
        Priority::Urgent => "Urgent",
    }
}

fn list_view(window: &Rc<Window>, project: &Project) -> gtk::Widget {
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_vexpand(true);
    let clamp = libadwaita::Clamp::new();
    clamp.set_maximum_size(1120);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_top(8);
    content.set_margin_bottom(20);
    content.set_margin_start(16);
    content.set_margin_end(16);
    let lanes = window.lanes(project);
    let tasks = window.visible_tasks(project);
    for lane in &lanes {
        let lane_tasks: Vec<&TaskItem> = tasks
            .iter()
            .filter(|task| task.lane_id == lane.id)
            .collect();
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let name = gtk::Label::new(Some(&lane.name));
        name.add_css_class("heading");
        name.set_xalign(0.0);
        let count = gtk::Label::new(Some(&lane_tasks.len().to_string()));
        count.add_css_class("dim-label");
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        let add = gtk::Button::from_icon_name("list-add-symbolic");
        add.add_css_class("flat");
        let this = window.clone();
        let lane_id = lane.id.clone();
        add.connect_clicked(move |_| dialogs::new_task(&this, Some(lane_id.clone())));
        header.append(&name);
        header.append(&count);
        header.append(&spacer);
        header.append(&add);
        content.append(&header);

        let frame = gtk::Frame::new(None);
        frame.add_css_class("card");
        let rows = gtk::Box::new(gtk::Orientation::Vertical, 0);
        if lane_tasks.is_empty() {
            let empty = gtk::Label::new(Some("No tasks"));
            empty.add_css_class("dim-label");
            empty.set_margin_top(10);
            empty.set_margin_bottom(10);
            rows.append(&empty);
        }
        for task in lane_tasks {
            rows.append(&list_row(window, project, task, &lanes));
        }
        frame.set_child(Some(&rows));
        content.append(&frame);
    }
    clamp.set_child(Some(&content));
    scroller.set_child(Some(&clamp));
    scroller.upcast()
}

fn list_row(
    window: &Rc<Window>,
    project: &Project,
    task: &TaskItem,
    lanes: &[Lane],
) -> gtk::Widget {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    row.set_margin_top(6);
    row.set_margin_bottom(6);
    row.set_margin_start(10);
    row.set_margin_end(6);
    let id = gtk::Label::new(Some(&task.id));
    id.add_css_class("caption");
    id.add_css_class("monospace");
    id.add_css_class("dim-label");
    id.set_width_chars(8);
    let title = gtk::Label::new(Some(&task.title));
    title.set_xalign(0.0);
    title.set_hexpand(true);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let kind = chip(kind_label(task.kind), "type-chip");
    let menu = gtk::MenuButton::new();
    menu.set_icon_name("view-more-symbolic");
    menu.add_css_class("flat");
    menu.set_popover(Some(&task_menu(window, project, task, lanes)));
    row.append(&id);
    row.append(&title);
    row.append(&kind);
    if task.priority != Priority::NoPriority {
        row.append(&chip(
            priority_label(task.priority),
            &format!("priority-{}", priority_key(task.priority)),
        ));
    }
    row.append(&menu);
    let button = gtk::Button::new();
    button.add_css_class("flat");
    button.add_css_class("task-list-row");
    button.set_halign(gtk::Align::Fill);
    button.set_child(Some(&row));
    if window.task.borrow().as_deref() == Some(task.id.as_str()) {
        button.add_css_class("selected-row");
    }
    window
        .task_rows
        .borrow_mut()
        .push((task.id.clone(), button.clone().upcast()));
    let this = window.clone();
    let task_id = task.id.clone();
    button.connect_clicked(move |_| this.open_task(task_id.clone()));
    button.upcast()
}

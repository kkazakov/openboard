// The five-state screenshot viewer: state buttons plus a separate System/Light/Dark selector.
const viewer = document.querySelector("[data-viewer]");
if (viewer) {
  const states = {
    overview: {
      caption: "The project overview: progress, what is due, and what just shipped.",
      alt: "OpenBoard on Linux: the project overview with progress, tasks due soon, recently completed work, labels, and modules.",
    },
    board: {
      caption: "The board: Backlog first, then populated lanes and work items with labels, priorities, and due dates.",
      alt: "OpenBoard on Linux: a Backlog-first Kanban board with cards in To Do, In Progress, and Review.",
    },
    "task-panel": {
      caption: "A selected task with its properties and the rendered notes preview in the trailing inspector.",
      alt: "OpenBoard on Linux: a task selected beside the board, showing status, type, priority, labels, due date, and rendered Markdown notes.",
    },
    search: {
      caption: "Grouped search across projects, tasks, and modules, with the query retained.",
      alt: "OpenBoard on Linux: the search dialog open over the board with grouped results for a query.",
    },
    settings: {
      caption: "Settings: appearance and, on its own page, repository and sync.",
      alt: "OpenBoard on Linux: the Settings window showing Appearance controls with a Repository & Sync page.",
    },
  };
  const tabs = [...viewer.querySelectorAll("[data-state]")];
  const themeButtons = [...viewer.querySelectorAll("[data-theme]")];
  const image = viewer.querySelector("#viewer-image");
  const caption = viewer.querySelector("#viewer-caption");
  const link = viewer.querySelector("#viewer-link");
  const figure = viewer.querySelector("#viewer-figure");
  let state = "overview";
  let choice = "system";
  const systemDark = () => matchMedia("(prefers-color-scheme: dark)").matches;

  function render() {
    const theme = choice === "system" ? (systemDark() ? "dark" : "light") : choice;
    const path = `shared/shots/${state}-${theme}.png`;
    image.src = path;
    image.alt = states[state].alt;
    caption.textContent = states[state].caption;
    link.href = path;
    figure.setAttribute("aria-labelledby", `tab-${state}`);
    for (const tab of tabs) {
      const active = tab.dataset.state === state;
      tab.setAttribute("aria-selected", String(active));
      tab.tabIndex = active ? 0 : -1;
    }
    for (const button of themeButtons) {
      button.setAttribute("aria-pressed", String(button.dataset.theme === choice));
    }
  }

  function chooseState(next) {
    state = next;
    render();
  }

  for (const tab of tabs) {
    tab.addEventListener("click", () => chooseState(tab.dataset.state));
    tab.addEventListener("keydown", (event) => {
      const index = tabs.indexOf(tab);
      let next = null;
      if (event.key === "ArrowRight") next = tabs[(index + 1) % tabs.length];
      if (event.key === "ArrowLeft") next = tabs[(index - 1 + tabs.length) % tabs.length];
      if (event.key === "Home") next = tabs[0];
      if (event.key === "End") next = tabs[tabs.length - 1];
      if (next) {
        event.preventDefault();
        next.focus();
        chooseState(next.dataset.state);
      }
    });
  }
  for (const button of themeButtons) {
    button.addEventListener("click", () => {
      choice = button.dataset.theme;
      render();
    });
  }
  matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => {
    if (choice === "system") render();
  });
  render();
}

// The hero window rises into place as the page starts to scroll.
const shot = document.querySelector(".hero-shot");
if (shot) {
  const lift = () => shot.style.setProperty("--lift", `${Math.max(0, 40 - scrollY / 6)}px`);
  addEventListener("scroll", lift, { passive: true });
  requestAnimationFrame(() => shot.style.setProperty("--lift", "18px"));
}

// Rows, cards and lists come in as you reach them.
const targets = document.querySelectorAll(".row-copy, .card, .rest-grid > div, .bench-grid > div, .dev-in, .faq-list dt, .steps li, .checks li, .facts > div");
targets.forEach((el, i) => {
  el.classList.add("rv");
  el.style.transitionDelay = `${(i % 4) * 60}ms`;
});
const seen = new IntersectionObserver((entries) => {
  for (const e of entries) if (e.isIntersecting) { e.target.classList.add("is-in"); seen.unobserve(e.target); }
}, { threshold: 0.12 });
targets.forEach((el) => seen.observe(el));

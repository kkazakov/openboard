// Facts every site version shows. The Pages workflow sets `version` from the latest release.
window.FACTS = {
  name: "OpenBoard",
  version: "0.1.0",
  macos: "macOS 15 or later",
  linux: "GTK4 and libadwaita on Linux",
  // Measured on Linux (CachyOS, GNOME Wayland) with the sample data, release build.
  appSize: "2.0 MB",
  idleCpu: "0.20%",
  idleRam: "269 MB",
  accounts: "0",
  repo: "https://github.com/igorsyrbu/openboard",
  dmg: "https://github.com/igorsyrbu/openboard/releases/latest/download/OpenBoard.dmg",
  linuxTar: "https://github.com/igorsyrbu/openboard/releases/latest/download/OpenBoard-linux.tar.gz",
  releases: "https://github.com/igorsyrbu/openboard/releases",
  build: "https://github.com/igorsyrbu/openboard#build-from-source",
  license: "https://github.com/igorsyrbu/openboard/blob/main/LICENSE",
};

(() => {
  const facts = window.FACTS;
  const fill = () => {
    for (const el of document.querySelectorAll("[data-fact]")) {
      const value = facts[el.dataset.fact];
      if (value !== undefined) el.textContent = value;
    }
    for (const el of document.querySelectorAll("[data-fact-href]")) {
      const value = facts[el.dataset.factHref];
      if (value !== undefined) el.setAttribute("href", value);
    }
  };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", fill);
  else fill();
})();

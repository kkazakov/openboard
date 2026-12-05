# Website

One landing page, plain HTML, CSS, and JavaScript with no build step: `index.html`, `styles.css`,
`main.js` (the five-state still viewer and reveal on scroll), and `shared/facts.js` (numbers and
links).

## Shared

- `shared/shots/`: the ten Linux screenshots from `tools/linux-snap.sh`, light and dark, at
  1440×900: `{overview,board,task-panel,search,settings}-{light,dark}.png`.
- `shared/icons/`: the ten app icons as light and dark tiles, from `tools/make_icon --tiles`.
- `shared/grain-*.svg`: the page grain.

The viewer uses the state buttons for Overview, Board, Task panel, Search, and Settings, and a
separate System/Light/Dark selector for the screenshots only; the site palette does not change.

## Preview

```bash
python3 -m http.server 4173 --directory site
```

Then open http://localhost:4173/.

Downloads point at `releases/latest/download/OpenBoard.dmg` and
`OpenBoard-linux.tar.gz`, which the release workflow attaches to every release, so the links never
change.

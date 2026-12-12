"use strict";

const $ = id => document.getElementById(id);
const titles = { queue: "Review queue", dismissed: "Dismissed", history: "Scan history" };
const types = { "function-hotspot": "Function hotspot", "unused-dependency": "Unused dependency" };
const basename = path => path.split("/").pop() || path;
let data = { repositories: [], findings: [] };
let view = "queue";
let root = "";
let priority = "";
let selected = null;
let toastTimer;

// Paths, symbols, imported metadata and dismissal reasons are all plain text.
function el(tag, cls, ...content) {
  const node = document.createElement(tag);
  node.className = cls;
  node.append(...content);
  return node;
}

function icon(id) {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  const use = document.createElementNS(ns, "use");
  use.setAttribute("href", `#icon-${id}`);
  svg.setAttribute("aria-hidden", "true");
  svg.append(use);
  return svg;
}

function button(cls, action, ...content) {
  const node = el("button", cls, ...content);
  node.onclick = action;
  return node;
}

function notify(text) {
  clearTimeout(toastTimer);
  $("toast").textContent = text;
  $("toast").hidden = false;
  toastTimer = setTimeout(() => { $("toast").hidden = true; }, 3000);
}

function copy(value, label) {
  const node = button("icon", async () => {
    try {
      await navigator.clipboard.writeText(value);
      notify(`${label} copied`);
    } catch {
      notify("Clipboard unavailable. Select the text to copy it.");
    }
  }, icon("copy"));
  node.title = `Copy ${label.toLowerCase()}`;
  node.setAttribute("aria-label", node.title);
  return node;
}

function empty(title, hint) {
  return el("div", "empty", icon("stack"), el("h2", "", title), el("p", "", hint));
}

async function request(url, options) {
  const res = await fetch(url, options);
  if (!res.ok) throw new Error(await res.text());
  return res.json();
}

function showError(error) {
  $("error").textContent = error.message;
  $("error").hidden = false;
}

async function refresh() {
  $("refresh").disabled = true;
  try {
    data = await request("/api/backlog");
    if (!data.repositories.some(repo => repo.root === root)) root = "";
    $("error").hidden = true;
    render();
  } catch (error) {
    showError(error);
  } finally {
    $("refresh").disabled = false;
  }
}

function navigation(open) {
  if (open === document.body.classList.contains("menu-open")) return;
  document.body.classList.toggle("menu-open", open);
  $("menu-button").setAttribute("aria-expanded", String(open));
  document.querySelector("main").inert = open;
  if (open) document.querySelector(`[data-view="${view}"]`).focus();
  else $("menu-button").focus();
}

function navigate(next, repo) {
  view = next;
  root = repo;
  priority = "";
  selected = null;
  $("type").value = "";
  $("search-field").value = "";
  $("list").scrollTop = 0;
  navigation(false);
  document.body.classList.remove("inspecting");
  render();
}

function render() {
  const history = view === "history";
  document.title = `Izanami · ${titles[view]}`;
  $("title").textContent = titles[view];
  $("scope").textContent = root || `All repositories · ${data.repositories.length} tracked`;
  $("toolbar").hidden = history;
  $("workspace").hidden = history;
  $("history").hidden = !history;
  for (const item of document.querySelectorAll("[data-view]")) {
    item.setAttribute("aria-pressed", String(item.dataset.view === view));
  }
  const scoped = data.findings.filter(f => !root || f.repository === root);
  const open = scoped.filter(f => f.dismissal === null).length;
  $("open-count").textContent = open;
  $("dismissed-count").textContent = scoped.length - open;
  const shown = data.findings.filter(f => (view === "dismissed") === (f.dismissal !== null));
  const counts = new Map();
  for (const f of shown) counts.set(f.repository, (counts.get(f.repository) || 0) + 1);
  const repos = ["", ...data.repositories.map(repo => repo.root)];
  $("repos").replaceChildren(...repos.map(path => {
    const name = path ? basename(path) : "All repositories";
    const count = path ? counts.get(path) || 0 : shown.length;
    const item = button("", () => navigate(view, path), icon(path ? "repo" : "grid"),
      el("strong", "", name), el("span", "", count));
    item.title = `${path || name} · ${count} ${view === "dismissed" ? "dismissed" : "open"}`;
    item.setAttribute("aria-pressed", String(path === root));
    return item;
  }));
  if (history) renderScans(counts);
  else renderQueue();
}

function renderQueue() {
  const search = $("search-field").value.trim().toLowerCase();
  const type = $("type").value;
  // Filtering preserves the order returned by the CLI's ranking code.
  const items = data.findings.filter(f =>
    (view === "dismissed") === (f.dismissal !== null) &&
    (!root || root === f.repository) && (!type || type === f.rule) &&
    [f.name, f.path, f.repository, `#${f.id}`, f.dismissal || ""]
      .some(value => value.toLowerCase().includes(search)));
  $("priorities").replaceChildren(...["", "high", "medium", "low"].map(level => {
    const count = items.filter(f => !level || f.priority === level).length;
    const item = button(`filter ${level}`, () => {
      priority = level;
      $("list").scrollTop = 0;
      renderQueue();
      $("priorities").querySelector('[aria-pressed="true"]').focus();
    }, level || "All", el("span", "", count));
    item.setAttribute("aria-pressed", String(level === priority));
    return item;
  }));
  const visible = items.filter(f => !priority || f.priority === priority);
  const current = visible.find(f => f.id === selected?.id) || visible[0];
  $("list").replaceChildren(...visible.map(f => {
    const where = el("span", "location", icon("repo"), el("span", "repository", basename(f.repository)),
      el("span", "sep", "/"), el("span", "filename", `${basename(f.path)}:${f.start}`));
    if (f.stale || f.partial) where.append(el("span", "flag", f.stale ? "Stale" : "Partial"));
    const row = button("finding", () => {
      document.body.classList.add("inspecting");
      inspect(f);
      if ($("back").offsetWidth) $("back").focus();
    }, el("span", "finding-name", f.name), el("span", `badge ${f.priority}`, f.priority), where);
    row.dataset.id = f.id;
    row.title = `${f.name}\n${f.repository}/${f.path}:${f.start}`;
    return row;
  }));
  $("detail").hidden = !current;
  if (current) {
    inspect(current);
    const row = $("list").querySelector('[aria-pressed="true"]');
    if (!document.body.classList.contains("inspecting")) row.scrollIntoView({ block: "nearest" });
  } else {
    selected = null;
    $("detail").replaceChildren();
    document.body.classList.remove("inspecting");
    if (!data.repositories.length) {
      $("list").append(empty("No repositories yet", "Run izanami scan /path/to/repo, then refresh."));
    } else if (type || priority || search) {
      $("list").append(empty("No matching findings", "Try another search or filter."),
        button("button reset", () => navigate(view, root), "Reset filters"));
    } else {
      $("list").append(view === "queue"
        ? empty("No open findings", "Check scan history for the latest coverage.")
        : empty("No dismissed findings", "Dismissed items will appear here while they remain active."));
    }
  }
}

function backToList() {
  document.body.classList.remove("inspecting");
  $("list").querySelector('[aria-pressed="true"]')?.focus();
}

function inspect(f) {
  selected = f;
  for (const row of $("list").children) {
    row.setAttribute("aria-pressed", String(row.dataset.id === String(f.id)));
  }
  const back = button("back", backToList, icon("back"), titles[view]);
  back.id = "back";
  const snapshot = data.repositories.find(repo => repo.root === f.repository).snapshot;
  const save = decision => review({ id: f.id, snapshot, ...decision });
  const action = f.dismissal === null
    ? button("button", () => dismiss(f, save), icon("archive"), "Dismiss")
    : button("button", () => save({ action: "reopen", previous: f.dismissal }), icon("refresh"), "Reopen");
  const meta = el("div", "meta", icon(f.context ? "box" : "code"), types[f.rule],
    el("span", "id", `#${f.id}`), action);
  const path = `${f.path}:${f.start}${f.end ? `–${f.end}` : ""}`;
  const file = el("div", "file", el("code", "", path), copy(path, "Location"));
  const detail = $("detail");
  const repo = el("span", "repository", basename(f.repository));
  repo.title = f.repository;
  detail.replaceChildren(back, meta, el("h2", "symbol", f.name), file,
    el("div", "byline", icon("repo"), repo, icon("commit"),
      el("code", "", f.revision.slice(0, 8)), copy(f.revision, "Revision")));
  if (f.stale || f.partial) {
    detail.append(el("p", "warning", f.stale
      ? "Stale evidence. Refresh the source scan or dependency report before acting."
      : "Partial evidence. The scan or import had limited coverage."));
  }
  if (f.dismissal !== null) detail.append(el("p", "warning", `Dismissed: ${f.dismissal}`));
  const tabs = el("div", "tabs");
  const body = el("div", "");
  const options = [["Overview", overview], ["History", showHistory]];
  if (f.commits) options.splice(1, 0, [`Commits (${f.commits.length})`, commits]);
  for (const [label, display] of options) {
    const tab = button("", () => {
      for (const item of tabs.children) item.setAttribute("aria-pressed", String(item === tab));
      // Detach the previous tab so a delayed history response cannot replace this one.
      const page = el("div", "tab-body");
      body.replaceChildren(page);
      display(page, f);
    }, label);
    tabs.append(tab);
  }
  detail.append(tabs, body);
  tabs.firstChild.click();
  detail.scrollTop = 0;
}

function overview(body, f) {
  if (f.commits) {
    const metric = (label, value) => el("div", "", el("strong", "", value), label);
    body.append(el("div", "metrics",
      metric("Cognitive", f.cognitive), metric("Edits", f.commits.length), metric("Active days", f.active_days)));
    body.append(el("p", "caption", `${f.window_days}-day window · Nesting ${f.nesting} · Cyclomatic ${f.cyclomatic}`));
  } else {
    const context = f.context;
    body.append(el("h3", "", "Build context"),
      el("p", "", [f.package, f.kind, context.tool, context.target, context.features.join(", ")].filter(Boolean).join(" · ")));
  }
  body.append(el("h3", "", "Why it surfaced"), el("p", "", f.reason),
    el("div", "suggestion", el("h3", "", "Suggested change"), el("p", "", f.suggestion)),
    el("h3", "", "Acceptance criteria"), el("p", "", f.acceptance),
    el("details", "", el("summary", "", `${f.confidence} confidence`), el("p", "", f.uncertainty)),
    el("p", "caption", `Last observed ${f.checked_at} UTC`));
}

function commits(body, f) {
  body.replaceChildren(...f.commits.map(id => el("div", "commit", icon("commit"),
    el("code", "", id), copy(id, "Commit"))));
}

async function showHistory(body, f) {
  body.textContent = "Loading saved evidence…";
  try {
    const versions = await request(`/api/history/${f.id}`);
    body.replaceChildren(...versions.map(v => {
      const e = v.evidence;
      const label = `${v.checked_at} UTC · ${v.revision.slice(0, 8)}`;
      const stats = e.commits ? `Cognitive ${e.cognitive} · ${e.commits.length} edits · ${e.active_days} active days` : e.context.tool;
      return el("details", "version", el("summary", "", label, el("small", "", stats)),
        el("code", "", v.revision), el("p", "", `${e.path}:${e.start}`), el("p", "", e.suggestion),
        el("p", "", e.uncertainty));
    }));
  } catch (error) {
    body.textContent = error.message;
  }
}

function renderScans(counts) {
  const section = $("history");
  section.replaceChildren(el("p", "caption", "Hotspots detected in the last 12 saved source scans, including dismissed findings. Partial scans may undercount."));
  const repositories = data.repositories.filter(r => !root || r.root === root);
  const max = repositories.reduce((largest, repo) =>
    Math.max(largest, ...repo.scans.map(s => s.hotspots)), 1);
  for (const repo of repositories) {
    const panel = el("article", "panel repo",
      el("div", "repo-title", icon("repo"), el("h2", "", basename(repo.root)),
        button("button", () => navigate("queue", repo.root), `${counts.get(repo.root) || 0} open`, icon("arrow"))),
      el("code", "", repo.root));
    if (!repo.scans.length) panel.append(el("p", "caption", "No source scans saved yet."));
    for (const scan of repo.scans) {
      const meter = el("meter", "");
      meter.max = max;
      meter.value = scan.hotspots;
      meter.setAttribute("aria-label", "Detected hotspots");
      const hash = el("code", "", scan.revision.slice(0, 8));
      hash.title = scan.revision;
      panel.append(el("div", "scan", el("span", "", scan.checked_at + " UTC"), hash, meter,
        el("strong", "", scan.hotspots), el("span", scan.partial ? "flag" : "", scan.partial ? "Partial" : "Complete")));
    }
    section.append(panel);
  }
  if (!data.repositories.length) section.append(empty("No scan history", "Run izanami scan /path/to/repo, then refresh."));
}

function dismiss(f, save) {
  $("subject").textContent = `#${f.id} · ${f.name}`;
  $("reason").value = "";
  $("dismiss-form").onsubmit = event => {
    event.preventDefault();
    const reason = $("reason").value.trim();
    if (!reason) return $("reason").focus();
    $("dismiss").close();
    save({ action: "dismiss", reason });
  };
  $("dismiss").showModal();
}

async function review(decision) {
  try {
    await request("/api/review", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(decision),
    });
    document.body.classList.remove("inspecting");
    await refresh();
    notify(`Finding #${decision.id} ${decision.action === "dismiss" ? "dismissed" : "reopened"}`);
  } catch (error) {
    showError(error);
  }
}

$("cancel").onclick = () => $("dismiss").close();
$("refresh").onclick = refresh;
$("menu-button").onclick = () => navigation(true);
$("scrim").onclick = () => navigation(false);
matchMedia("(max-width: 1120px)").onchange = () => navigation(false);
for (const item of document.querySelectorAll("[data-view]")) {
  item.onclick = () => navigate(item.dataset.view, root);
}
$("search-field").oninput = renderQueue;
$("type").onchange = renderQueue;
document.addEventListener("keydown", event => {
  if ($("dismiss").open) return;
  if (event.key === "Escape") {
    if (document.body.classList.contains("menu-open")) navigation(false);
    else if (document.body.classList.contains("inspecting")) backToList();
  }
  if (event.key === "/" && view !== "history" && event.target !== $("search-field")) {
    event.preventDefault();
    navigation(false);
    document.body.classList.remove("inspecting");
    $("search-field").focus();
  }
});
refresh();

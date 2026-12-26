import { useEffect, useState, useRef } from "react";

import { invoke } from "@tauri-apps/api/core";
import {
  LayoutDashboard,
  History,
  ChartNoAxesColumn,
  Columns2,
  Activity,
  Settings,
  ShieldCheck,
  RefreshCw,
  CheckCircle2,
  XCircle,
  Terminal,
  ChevronRight,
  Folder,
  Search,
  ArrowRight,
  ArrowLeftRight,
  Sun,
  Moon,
  Monitor,
  ChevronDown,
} from "lucide-react";
import logo from "../icon.svg";
import "./style.css";

type Run = {
  id: number;
  label: string;
  time: number;
  duration: number;
  exit: number | null;
  baseline: number | null;
};
type Data = {
  location: string;
  projects: { id: number; path: string; count: number }[];
  runs: Run[];
  selected?: number;
  schema?: number;
  missing?: boolean;
};
type Snapshot = {
  platform: string;
  directory: string;
  runtimes: Record<string, string>;
  environment: string[];
  files: string[];
  diagnostics: Record<string, unknown>;
  git: null | { branch: string | null; commit: string | null; clean: boolean };
};
type Detail = {
  before?: Snapshot;
  after: Snapshot;
  partial?: boolean;
  changes?: {
    category: string;
    item: string;
    before: string | null;
    after: string | null;
  }[];
};
const pages = [
  "Dashboard",
  "History",
  "Timeline",
  "Compare",
  "Diagnostics",
  "Settings",
];
const icons = [
  LayoutDashboard,
  History,
  ChartNoAxesColumn,
  Columns2,
  Activity,
  Settings,
];
const format = new Intl.DateTimeFormat(undefined, {
  month: "short",
  day: "numeric",
  hour: "numeric",
  minute: "2-digit",
});
const date = (r: Run) =>
  Math.abs(r.time) > 8640000000000
    ? "Unknown date"
    : format.format(r.time * 1000);
const duration = (ms: number) =>
  ms < 1000 ? ms + " ms" : (ms / 1000).toFixed(2) + " s";
const label = (r: Run) =>
  "#" +
  r.id +
  "  " +
  r.label +
  " · " +
  date(r) +
  " · " +
  (r.exit === 0 ? "Passed" : "Failed");
const explanations: Record<string, string> = {
  environment:
    "A tracked input differs. Check how your shell or project sets this variable.",
  "dependency/configuration":
    "The file changed or its tracking changed. Review the manifest, lockfile or configuration.",
  runtime: "Check the selected toolchain and executable search order.",
  git: "Check the revision and local edits that were present during each run.",
  platform:
    "Native tools and dependencies may behave differently on this platform.",
};
function Summary({ s }: { s: Snapshot }) {
  const g = s.git;
  return (
    <article className="panel summary">
      <h3>System</h3>
      {s.platform}
      <p>Working directory · {s.directory || "."}</p>
      <h3>Git</h3>
      {g
        ? [
            g.branch || "Detached",
            g.commit?.slice(0, 10),
            g.clean ? "Clean" : "Modified",
          ]
            .filter(Boolean)
            .join(" · ")
        : "Unavailable"}
      <h3>Runtimes</h3>
      {Object.entries(s.runtimes).map(([name, v]) => (
        <div key={name}>
          <b>{name}</b> · {v}
        </div>
      ))}
      {!Object.keys(s.runtimes).length && "None recorded"}
      {Object.entries(s.diagnostics).map(([name, v]) => (
        <div key={name}>
          <b>{name}</b> ·{" "}
          {Object.entries(v as object).map(([key, value]) => (
            <div key={key}>
              {key.replaceAll("_", " ")} ·{" "}
              {Array.isArray(value)
                ? value.join(", ") || "None"
                : String(value)}
            </div>
          ))}
        </div>
      ))}
      <h3>Dependencies & configuration</h3>
      {s.files.map((x) => (
        <code key={x}>{x}</code>
      ))}
      {!s.files.length && "No tracked files"}
      <h3>Environment</h3>
      {s.environment.map((x) => (
        <code key={x}>{x}</code>
      ))}
      {!s.environment.length && "None recorded"}
      <p>Only variable names are shown.</p>
    </article>
  );
}

export function App() {
  const [origin, back] = useState(-1);
  const [data, setData] = useState<Data>(),
    [detail, setDetail] = useState<Detail>(),
    [error, setError] = useState(""),
    [loading, busy] = useState(true);
  const [page, go] = useState(0),
    [theme, setTheme] = useState(localStorage.getItem("theme") || "System");
  const [after, setAfter] = useState(0),
    [before, setBefore] = useState(0);
  const [query, search] = useState(""),
    [status, filter] = useState("All"),
    [limit, show] = useState(50);
  const seq = useRef(0),
    main = useRef<HTMLElement>(null);
  const runs = data?.runs || [],
    project = data?.projects.find((p) => p.id === data.selected);
  const current = runs.find((r) => r.id === after),
    old = runs.find((r) => r.id === before);
  function choose(r: Run, list = runs) {
    setAfter(r.id);
    setBefore(
      list.find((x) => x.id === r.baseline)?.id ||
        list.find((x) => x.id < r.id)?.id ||
        list.find((x) => x.id !== r.id)?.id ||
        0,
    );
  }
  async function load(id?: number) {
    const token = ++seq.current;
    busy(true);
    setError("");
    setDetail(undefined);
    setData(undefined);
    try {
      const d = await invoke<Data>("history", { project: id });
      if (token !== seq.current) return;
      setData(d);
      back(-1);
      search("");
      filter("All");
      show(50);
      if (d.runs.length) choose(d.runs[0], d.runs);
    } catch (e) {
      if (token === seq.current) setError(String(e));
    } finally {
      if (token === seq.current) busy(false);
    }
  }
  useEffect(() => {
    load();
  }, []);
  useEffect(() => {
    const media = matchMedia("(prefers-color-scheme: dark)");
    const apply = () => {
      document.documentElement.dataset.theme =
        theme === "System" ? (media.matches ? "Dark" : "Light") : theme;
    };
    apply();
    media.addEventListener("change", apply);
    localStorage.setItem("theme", theme);
    return () => media.removeEventListener("change", apply);
  }, [theme]);
  useEffect(() => {
    main.current?.scrollTo(0, 0);
    main.current?.focus();
  }, [page]);
  useEffect(() => {
    setDetail(undefined);
    if (data) setError("");
    if (!data || !current || !(page === 4 || (page === 3 && old))) return;
    let live = true;
    invoke<Detail>("history", {
      project: data.selected,
      run: after,
      before: page === 3 ? before : null,
    })
      .then((d) => {
        if (live) setDetail(d);
      })
      .catch((e) => {
        if (live) setError(String(e));
      });
    return () => {
      live = false;
    };
  }, [data, page, after, before]);
  function open(r: Run, p: number) {
    back(page);
    choose(r);
    go(p);
  }
  const failure = runs.find(
    (r) => r.exit !== 0 && r.baseline && r.baseline >= runs[runs.length - 1].id,
  );
  const passed = runs.filter((r) => r.exit === 0).length;
  const visible = runs.filter(
    (r) =>
      (r.label + " #" + r.id)
        .toLowerCase()
        .includes(query.trim().toLowerCase()) &&
      (status === "All" || (r.exit === 0) === (status === "Passed")),
  );
  const chart = runs.slice(0, 48).reverse(),
    max = Math.max(...chart.map((r) => r.duration), 1);
  const pick = (name: string, id: number, select: (id: number) => void) => (
    <label>
      {name}
      <select value={id} onChange={(e) => select(+e.target.value)}>
        {runs.map((r) => (
          <option key={r.id} value={r.id}>
            {label(r)}
          </option>
        ))}
      </select>
    </label>
  );
  const list = (rows: Run[]) =>
    rows.map((r, i) => (
      <div className={page === 2 ? "row event" : "row"} key={r.id}>
        <button
          className="run"
          onClick={() => open(r, 4)}
          title={"Inspect " + label(r)}
        >
          <Terminal />
          <bdi>{r.label}</bdi>
          <small>#{r.id}</small>
          <span className={r.exit === 0 ? "good" : "bad"}>
            {r.exit === 0 ? "Passed" : "Failed"}
            {r.exit !== 0 ? " · " + (r.exit ?? "signal") : ""}
          </span>
          <small className="duration">{duration(r.duration)}</small>
          <small className="date">{date(r)}</small>
          <ChevronRight />
        </button>
        {page === 2 && rows[i + 1] && (
          <button
            className="between"
            onClick={() => {
              back(2);
              setBefore(rows[i + 1].id);
              setAfter(r.id);
              go(3);
            }}
          >
            <Columns2 /> Compare #{rows[i + 1].id} → #{r.id}
          </button>
        )}
      </div>
    ));
  return (
    <>
      <aside>
        <strong>
          <img src={logo} alt="" />
          <span>WhyChanged</span>
        </strong>
        <nav>
          {pages.map((p, i) => {
            const Icon = icons[i];
            return (
              <button
                key={p}
                aria-current={page === i ? "page" : undefined}
                title={p}
                aria-label={p}
                onClick={() => {
                  back(-1);
                  go(i);
                }}
              >
                <Icon />
                <span>{p}</span>
              </button>
            );
          })}
        </nav>
        <footer>
          <ShieldCheck />
          <span>Local · Read-only</span>
        </footer>
      </aside>
      <main ref={main} tabIndex={-1}>
        <header>
          <div className="project">
            <Folder />
            <bdi>{project?.path.split(/[\\/]/).pop() || "Select project"}</bdi>
            <ChevronDown />
            <select
              aria-label="Project"
              title={project?.path}
              value={project?.id || ""}
              disabled={!project}
              onChange={(e) => load(+e.target.value)}
            >
              {data?.projects.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.path} ({p.count})
                </option>
              ))}
            </select>
          </div>
          <button
            disabled={loading}
            title="Refresh history"
            aria-label="Refresh history"
            onClick={() => load(project?.id)}
          >
            <RefreshCw />
          </button>
        </header>
        <section key={page}>
          {origin >= 0 && (page === 3 || page === 4) && (
            <button onClick={() => go(origin)}>
              ← Back to {pages[origin]}
            </button>
          )}
          <h1>{pages[page]}</h1>
          {error && (
            <div role="alert" className="panel summary">
              {error} <button onClick={() => load(project?.id)}>Retry</button>
            </div>
          )}
          {loading ? (
            <p role="status">Loading local history…</p>
          ) : page === 5 ? (
            <article className="panel summary">
              <h3>Appearance</h3>
              <div className="flex">
                {["System", "Light", "Dark"].map((t, i) => {
                  const Icon = [Monitor, Sun, Moon][i];
                  return (
                    <button
                      key={t}
                      aria-pressed={theme === t}
                      onClick={() => setTheme(t)}
                    >
                      <Icon />
                      {t}
                    </button>
                  );
                })}
              </div>
              <h3>Local history</h3>
              <code>{data?.location || "Unavailable"}</code>
              <p>
                {data?.schema
                  ? "SQLite schema " + data.schema
                  : "No database connected"}{" "}
                · Read-only
              </p>
              <p>
                WhyChanged reads recorded snapshots on this device. It never
                runs project commands or sends history over the network. Paths,
                branch names and runtime versions can be sensitive.
              </p>
              <p>
                Launch with WHICHANGED_DATA_DIR set to your CLI data folder to
                use another history.
              </p>
            </article>
          ) : !runs.length ? (
            !error && (
              <article className="panel summary">
                <h2>
                  {data?.missing ? "No local database yet" : "No runs recorded"}
                </h2>
                <p>
                  Record a command with the WhyChanged CLI in your project, then
                  refresh.
                </p>
                <code>whychanged run -- cargo test</code>
                <p>{data?.location}</p>
              </article>
            )
          ) : (
            <>
              {project && project.count > runs.length && (
                <p>
                  Showing the latest {runs.length} of {project.count} runs.
                </p>
              )}
              {page === 0 && (
                <div className="stats">
                  {["Recorded runs", "Passed", "Failed"].map((t, i) => {
                    const Icon = [Terminal, CheckCircle2, XCircle][i];
                    return (
                      <button
                        key={t}
                        className="panel"
                        onClick={() => {
                          filter(i ? t : "All");
                          search("");
                          go(1);
                        }}
                      >
                        <Icon />
                        <span>{t}</span>
                        <b>{[runs.length, passed, runs.length - passed][i]}</b>
                      </button>
                    );
                  })}
                </div>
              )}
              {(page === 0 || page === 2) && (
                <article className="panel chart">
                  <div className="flex">
                    <h2>Run duration</h2>
                    <small>
                      <span className="key">Passed</span>{" "}
                      <span className="key failed">Failed</span> · Peak{" "}
                      {duration(max)}
                    </small>
                  </div>
                  <div className="bars">
                    {chart.map((r) => (
                      <button
                        key={r.id}
                        className={r.exit === 0 ? "pass" : "fail"}
                        title={label(r) + " · " + duration(r.duration)}
                        aria-label={label(r) + " · " + duration(r.duration)}
                        onClick={() => open(r, 4)}
                      >
                        <i
                          style={{
                            height: Math.max(6, (100 * r.duration) / max) + "%",
                          }}
                        />
                      </button>
                    ))}
                  </div>
                  <div className="flex">
                    <small>{date(chart[0])}</small>
                    <small>Latest</small>
                  </div>
                </article>
              )}
              {page === 0 && (
                <>
                  {failure && (
                    <button
                      className="investigate"
                      onClick={() => open(failure, 3)}
                    >
                      <XCircle />
                      <bdi>
                        Investigate {failure.label} #{failure.id}
                      </bdi>
                      <span>Compare with success #{failure.baseline}</span>
                      <ArrowRight />
                    </button>
                  )}
                  <div className="flex">
                    <h2>Recent commands</h2>
                    <button
                      onClick={() => {
                        filter("All");
                        search("");
                        go(1);
                      }}
                    >
                      View history <ArrowRight />
                    </button>
                  </div>
                  <article className="panel">{list(runs.slice(0, 6))}</article>
                </>
              )}
              {page === 1 && (
                <div className="flex filters">
                  <label>
                    <Search />
                    <input
                      aria-label="Search history"
                      placeholder="Search command or #ID"
                      type="search"
                      value={query}
                      onChange={(e) => {
                        show(50);
                        search(e.target.value);
                      }}
                    />
                  </label>
                  <select
                    aria-label="Result"
                    value={status}
                    onChange={(e) => {
                      show(50);
                      filter(e.target.value);
                    }}
                  >
                    {["All", "Passed", "Failed"].map((s) => (
                      <option key={s}>{s}</option>
                    ))}
                  </select>
                </div>
              )}
              {(page === 1 || page === 2) && (
                <>
                  <article className="panel">
                    {page === 1 && !visible.length ? (
                      <p className="summary">
                        No matching runs. Try another command or result.
                      </p>
                    ) : (
                      list((page === 1 ? visible : runs).slice(0, limit))
                    )}
                  </article>
                  {limit < (page === 1 ? visible : runs).length && (
                    <button onClick={() => show(limit + 50)}>Show more</button>
                  )}
                </>
              )}
              {page === 4 && (
                <>
                  {pick("Recorded run", after, (id) =>
                    choose(runs.find((r) => r.id === id)!),
                  )}
                  <div className="flex">
                    <p>
                      Exit {current?.exit ?? "unavailable"} ·{" "}
                      {duration(current!.duration)}
                    </p>
                    {old && (
                      <button onClick={() => go(3)}>
                        Compare with{" "}
                        {before === current?.baseline ? "last success " : ""}#
                        {before}
                        <ArrowRight />
                      </button>
                    )}
                  </div>
                </>
              )}
              {page === 3 &&
                (!old ? (
                  <p>Record a second run to compare snapshots.</p>
                ) : (
                  <>
                    <div className="pair">
                      {pick("Before", before, setBefore)}
                      {pick("After", after, setAfter)}
                    </div>
                    <div className="flex">
                      <p>
                        {after === before
                          ? "Select two different runs."
                          : current?.baseline === before
                            ? "Compared with the last success for this command and directory."
                            : "Manual pair · Commands or directories may differ."}
                      </p>
                      <button
                        title="Swap runs"
                        aria-label="Swap runs"
                        onClick={() => {
                          setBefore(after);
                          setAfter(before);
                        }}
                      >
                        <ArrowLeftRight />
                      </button>
                    </div>
                  </>
                ))}
              {(page === 4 || (page === 3 && old && after !== before)) &&
                (!detail ? (
                  !error && <p role="status">Reading snapshots…</p>
                ) : (
                  <>
                    {detail.changes && (
                      <>
                        <h2>
                          {detail.changes.length
                            ? detail.changes.length +
                              " recorded change" +
                              (detail.changes.length === 1 ? "" : "s")
                            : "No recorded changes"}
                        </h2>
                        <p>
                          Only tracked inputs are compared. Differences do not
                          prove a cause.
                        </p>
                        {detail.partial && (
                          <p>
                            Git coverage or environment fingerprint
                            compatibility is incomplete.
                          </p>
                        )}
                        {detail.changes.map((c) => (
                          <article
                            key={c.category + c.item}
                            className="panel change"
                          >
                            <b>{c.item}</b> · {c.category}
                            <div className="pair">
                              <code>{c.before ?? "Not recorded"}</code>
                              <code>{c.after ?? "Not recorded"}</code>
                            </div>
                            <small>{explanations[c.category]}</small>
                          </article>
                        ))}
                      </>
                    )}
                    <div className={detail.before ? "pair" : ""}>
                      {detail.before && <Summary s={detail.before} />}
                      <Summary s={detail.after} />
                    </div>
                  </>
                ))}
            </>
          )}
        </section>
      </main>
    </>
  );
}

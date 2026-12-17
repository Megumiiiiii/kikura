import React, { useEffect, useMemo, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import "./styles.css";
import "./workspace.css";

const PRESETS = {
  "opencode-go": { label: "OpenCode Go", base: "https://opencode.ai/zen/go/v1", model: "subq-savant-1.4" },
  subq: { label: "SubQ Savant", base: "https://api.subq.ai/v1", model: "subq-savant-1.4" },
  opencode: { label: "OpenCode Zen", base: "https://opencode.ai/zen/v1", model: "qwen3-coder" },
  commandcode: { label: "CommandCode", base: "https://api.commandcode.ai/provider/v1", model: "deepseek-v4.1-flash" },
  openrouter: { label: "OpenRouter", base: "https://openrouter.ai/api/v1", model: "google/gemini-2.5-flash" },
  custom: { label: "Custom / local endpoint", base: "http://127.0.0.1:8080/v1", model: "" },
};

const svgProps = {
  fill: "none",
  stroke: "currentColor",
  strokeWidth: 2.2,
  strokeLinecap: "round",
  strokeLinejoin: "round",
  "aria-hidden": "true",
};
const IconCheck = ({ size = 12 }) => (
  <svg viewBox="0 0 24 24" width={size} height={size} {...svgProps}><path d="M5 12.6l4.2 4.2L19 7.2" /></svg>
);
const IconCross = ({ size = 12 }) => (
  <svg viewBox="0 0 24 24" width={size} height={size} {...svgProps}><path d="M6 6l12 12M18 6L6 18" /></svg>
);
const IconPlay = ({ size = 10 }) => (
  <svg viewBox="0 0 24 24" width={size} height={size} fill="currentColor" aria-hidden="true"><path d="M7.5 5.2v13.6L19.4 12z" /></svg>
);
const IconSearch = () => (
  <svg viewBox="0 0 24 24" width="16" height="16" {...svgProps}><circle cx="11" cy="11" r="6.5" /><path d="M16 16l4.5 4.5" /></svg>
);
const IconChevron = () => (
  <svg viewBox="0 0 24 24" width="13" height="13" {...svgProps}><path d="M6 9.5l6 6 6-6" /></svg>
);

function fmtTime(t) {
  if (t == null || isNaN(t)) return "";
  const s = Math.round(t);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${String(sec).padStart(2, "0")}` : `${m}:${String(sec).padStart(2, "0")}`;
}
function fmtNum(n) {
  return String(Math.round(Number(n) || 0)).replace(/\B(?=(\d{3})+(?!\d))/g, ".");
}
function normNums(s) {
  return String(s || "").replace(/(\d),(\d{3})\b/g, "$1.$2");
}
function fmtDuration(s) {
  if (s == null || isNaN(s) || s <= 0) return "";
  const mins = Math.round(s / 60);
  if (mins >= 60) return `${Math.floor(mins / 60)}h ${mins % 60}m`;
  return `${mins}m`;
}
function fmtWall(ms) {
  const s = (ms || 0) / 1000;
  const total = Math.round(s);
  if (total >= 120) return `${Math.floor(total / 60)}m ${total % 60}s`;
  return `${s.toFixed(1)}s`;
}
function pct(x) {
  return `${Math.round((x || 0) * 100)}%`;
}
function numOr(v, fallback) {
  const n = Number(v);
  return Number.isFinite(n) && n > 0 ? n : fallback;
}

function Verdict({ c }) {
  if (!c) return null;
  const ok = c.verified;
  const ratio = c.match_ratio != null ? ` ${Math.round(c.match_ratio * 100)}%` : "";
  return (
    <span className={`badge${ok ? "" : " bad"}`} title={ok ? "Quote matched verbatim against the raw transcript" : "Quote did not match the transcript"}>
      {ok ? <IconCheck /> : <IconCross />}
      {ok ? `verbatim${ratio}` : "unverified"}
    </span>
  );
}

async function openLink(e, url) {
  if (!url) return;
  e.preventDefault();
  try {
    await openUrl(url);
  } catch {
    window.open(url, "_blank");
  }
}

function Cite({ label, c, tone }) {
  if (!c) return null;
  return (
    <div className={`quote${tone ? " " + tone : ""}`}>
      <div className="label">{label}</div>
      <p>“{c.quote}”</p>
      <div className="meta">
        <Verdict c={c} />
        {c.t != null && c.time_url ? (
          <a className="tsbtn" href={c.time_url} onClick={(e) => openLink(e, c.time_url)}>
            <IconPlay />
            {fmtTime(c.t)}
          </a>
        ) : c.t != null ? (
          <span className="tsbtn">{fmtTime(c.t)}</span>
        ) : null}
        <span className="src">{c.episode_title || c.episode_id}</span>
        {c.episode_date ? <span>{c.episode_date}</span> : null}
      </div>
    </div>
  );
}

function MindCard({ m }) {
  return (
    <article className="card">
      <div className="cardhead">
        <h3>{m.topic}</h3>
        <span className="who">{m.person}</span>
      </div>
      <Cite label="Before" c={m.before} tone="before" />
      <div className="arrow" aria-hidden="true">↓</div>
      <Cite label="After" c={m.after} tone="after" />
      {m.summary && <p className="summarytext">{normNums(m.summary)}</p>}
    </article>
  );
}

function AbandonedCard({ a }) {
  return (
    <article className="card">
      <h3>{a.prediction}</h3>
      <Cite label="Made in" c={a.made_in} tone="before" />
      {a.summary && <p className="summarytext">{normNums(a.summary)}</p>}
    </article>
  );
}

function DebateCard({ d }) {
  return (
    <article className="card">
      <div className="cardhead">
        <h3>{d.topic}</h3>
        <span className="who">two episodes, opposite sides</span>
      </div>
      <Cite label="Side A" c={d.a} tone="before" />
      <div className="arrow" aria-hidden="true">⇅</div>
      <Cite label="Side B" c={d.b} tone="after" />
      {d.summary && <p className="summarytext">{normNums(d.summary)}</p>}
    </article>
  );
}

function RagPanel({ view }) {
  const rag = view.rag;
  if (!rag) return null;
  const queries = rag.queries || [];
  const v = view.verification || {};
  const savantRate = v.total ? (v.verified || 0) / v.total : 0;
  return (
    <div className="card ragcard">
      <h3>One request vs. chunked RAG</h3>
      <div className="who">
        Savant sees everything in one pass; the baseline retrieves the top {rag.top_k} chunks of ~{rag.chunk_chars} chars with BM25 and answers with {rag.provider} / {rag.model}.
      </div>
      <div className="metrics">
        <div className="metric">
          <div className="k">Savant whole-archive</div>
          <div className="v">{pct(savantRate)}</div>
          <div className="d">{v.verified || 0}/{v.total || 0} quotes verbatim</div>
          <div className="bar ok"><i style={{ width: `${savantRate * 100}%` }} /></div>
        </div>
        <div className="metric dim">
          <div className="k">Chunked RAG</div>
          <div className="v">{pct(rag.avg_quote_recall)}</div>
          <div className="d">avg quote recall ({queries.length} questions)</div>
          <div className="bar"><i style={{ width: `${rag.avg_quote_recall * 100}%` }} /></div>
        </div>
        <div className="metric dim">
          <div className="k">RAG quote hits</div>
          <div className="v">{pct(rag.quote_hit_rate)}</div>
          <div className="d">≥ 60% of the quoted words recovered</div>
          <div className="bar"><i style={{ width: `${rag.quote_hit_rate * 100}%` }} /></div>
        </div>
        <div className="metric dim">
          <div className="k">RAG episode hits</div>
          <div className="v">{pct(rag.episode_hit_rate)}</div>
          <div className="d">named the right episode</div>
          <div className="bar"><i style={{ width: `${rag.episode_hit_rate * 100}%` }} /></div>
        </div>
      </div>
      <details className="answers">
        <summary>Show the {queries.length} baseline answers</summary>
        {queries.map((q, i) => (
          <div className="qrow" key={i}>
            <div className="qmeta">{q.kind} · quote recall {pct(q.quote_recall)} · right episode {q.right_episode ? "yes" : "no"}</div>
            <div className="q">{q.question}</div>
            <div className="a">{normNums(q.answer)}</div>
          </div>
        ))}
      </details>
    </div>
  );
}

function SummaryPanel({ view }) {
  const sum = view.summary || {};
  const eps = sum.episodes || [];
  const run = sum.run || null;
  const [q, setQ] = useState("");
  const tagsByEp = useMemo(() => {
    const map = {};
    const add = (id, label) => {
      if (!id) return;
      if (!map[id]) map[id] = [];
      if (!map[id].includes(label)) map[id].push(label);
    };
    (view.mind_changes || []).forEach((m) => {
      add(m.before?.episode_id, "Mind change");
      add(m.after?.episode_id, "Mind change");
    });
    (view.abandoned_predictions || []).forEach((a) => add(a.made_in?.episode_id, "Abandoned prediction"));
    (view.phantom_debates || []).forEach((d) => {
      add(d.a?.episode_id, "Phantom debate");
      add(d.b?.episode_id, "Phantom debate");
    });
    return map;
  }, [view]);
  const filtered = useMemo(() => {
    const needle = q.trim().toLowerCase();
    if (!needle) return eps;
    return eps.filter(
      (e) =>
        (e.title || "").toLowerCase().includes(needle) ||
        (e.summary || "").toLowerCase().includes(needle) ||
        (e.takeaway || "").toLowerCase().includes(needle) ||
        (e.key_points || []).some((kp) => kp.toLowerCase().includes(needle)) ||
        (e.date || "").includes(needle)
    );
  }, [q, eps]);
  return (
    <>
      <div className="sum-note">
        <span><b>{eps.length} featured videos</b> — full breakdowns for episodes cited by the findings</span>
        {run && (
          <span className="sum-meta">
            Separate pass · {run.requests} request{run.requests > 1 ? "s" : ""} · {fmtNum(run.prompt_tokens || run.bundle_tokens)} prompt tokens · {fmtWall(run.elapsed_ms)}
          </span>
        )}
      </div>
      {eps.length > 6 && (
        <div className="filter">
          <div className="search">
            <IconSearch />
            <input type="search" value={q} onChange={(e) => setQ(e.target.value)} placeholder={`Filter ${eps.length} video summaries…`} />
          </div>
          <span className="cnt">{filtered.length} of {eps.length}</span>
        </div>
      )}
      {filtered.map((e) => {
        const tags = tagsByEp[e.episode_id] || [];
        const dur = fmtDuration(e.duration_s);
        return (
          <article className="card ep" key={e.episode_id}>
            <div className="ephead">
              <div className="eptitle">
                {e.url ? (
                  <a href={e.url} onClick={(ev) => openLink(ev, e.url)}>{e.title || e.episode_id}</a>
                ) : (
                  <span>{e.title || e.episode_id}</span>
                )}
                {tags.length > 0 && (
                  <div className="eptags">
                    {tags.map((t) => <span className="eptag" key={t}>{t}</span>)}
                  </div>
                )}
              </div>
              <div className="epmeta">
                {e.date && <span>{e.date}</span>}
                {dur && <span>{dur}</span>}
              </div>
            </div>
            <p className="epbody">{normNums(e.summary)}</p>
            {e.key_points?.length > 0 && (
              <ul className="eppoints">
                {e.key_points.map((pt, i) => <li key={i}>{normNums(pt)}</li>)}
              </ul>
            )}
            {e.takeaway && (
              <div className="eptakeaway">
                <span className="k">Takeaway</span>
                <span>{normNums(e.takeaway)}</span>
              </div>
            )}
          </article>
        );
      })}
    </>
  );
}

function App() {
  const [state, setState] = useState(null);
  const [busy, setBusy] = useState("");
  const [elapsed, setElapsed] = useState(0);
  const [progress, setProgress] = useState(null);
  const [logs, setLogs] = useState([]);
  const [showLogs, setShowLogs] = useState(true);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [tab, setTab] = useState("mind_changes");

  const [srcType, setSrcType] = useState("local");
  const [local, setLocal] = useState({ dir: "", show: "" });
  const [rss, setRss] = useState({ url: "", limit: "50" });
  const [apple, setApple] = useState({ url: "", country: "us", limit: "50" });
  const [yt, setYt] = useState({
    channel: "", show: "", limit: "120", workers: "6", lang: "en.*", proxy: "", auto_proxy: true, yt_dlp: "yt-dlp",
  });

  const [provider, setProvider] = useState({
    preset: "opencode-go", base_url: PRESETS["opencode-go"].base, model: PRESETS["opencode-go"].model,
    api_key: "", reasoning: "low", stream: true,
  });
  const [adv, setAdv] = useState({ budget_tokens: "3600000", max_tokens: "64000" });
  const [ragOpts, setRagOpts] = useState({ top_k: "8", chunk_chars: "1200", max_tokens: "900", limit_queries: "0" });

  const archive = state?.archive || null;
  const view = state?.view || null;
  const resultsRef = useRef(null);
  const logListRef = useRef(null);

  function pushLog(text, kind = "info") {
    const now = new Date();
    const time = now.toTimeString().slice(0, 8);
    setLogs((prev) => {
      const next = [...prev, { time, text, kind }];
      return next.length > 300 ? next.slice(next.length - 300) : next;
    });
  }

  useEffect(() => {
    invoke("workspace_state_cmd")
      .then((res) => setState(res))
      .catch((e) => setError(String(e)));
  }, []);

  useEffect(() => {
    let unlisten = null;
    let disposed = false;
    listen("kikura-progress", (event) => {
      const p = event.payload || {};
      setProgress({
        phase: p.phase || "",
        current: p.current ?? null,
        total: p.total ?? null,
        percent: p.percent ?? null,
        message: p.message || "",
      });
      if (p.message) {
        pushLog(p.message, "info");
      }
    }).then((fn) => {
      if (disposed) {
        fn();
      } else {
        unlisten = fn;
      }
    });
    return () => {
      disposed = true;
      if (unlisten) unlisten();
    };
  }, []);

  useEffect(() => {
    if (showLogs && logListRef.current) {
      logListRef.current.scrollTop = logListRef.current.scrollHeight;
    }
  }, [logs, showLogs]);

  useEffect(() => {
    if (!view || !resultsRef.current) return;
    const t = setTimeout(() => {
      resultsRef.current?.scrollIntoView({ behavior: "smooth", block: "start" });
    }, 120);
    return () => clearTimeout(t);
  }, [view?.run?.prompt_tokens, view?.run?.elapsed_ms, view?.summary?.episodes?.length, view?.rag?.queries?.length]);

  useEffect(() => {
    if (!busy) {
      setElapsed(0);
      return;
    }
    const t = setInterval(() => setElapsed((v) => v + 1), 1000);
    return () => clearInterval(t);
  }, [busy]);

  async function runCmd(cmd, args, label) {
    setError("");
    setNotice("");
    setBusy(label);
    setProgress({ phase: cmd, current: null, total: null, percent: null, message: label });
    setShowLogs(true);
    pushLog(label, "start");
    try {
      const res = await invoke(cmd, args);
      setState(res);
      if (res?.notice) {
        setNotice(res.notice);
        pushLog(res.notice, "ok");
      }
      return res;
    } catch (e) {
      const msg = String(e);
      setError(msg);
      pushLog(`Error: ${msg}`, "error");
      return null;
    } finally {
      setBusy("");
      setProgress(null);
    }
  }

  function providerPayload() {
    return {
      provider: provider.preset,
      base_url: provider.base_url,
      model: provider.model,
      api_key: provider.api_key,
      reasoning: provider.reasoning,
      stream: !!provider.stream,
    };
  }

  function onPresetChange(name) {
    const p = PRESETS[name];
    setProvider((v) => ({ ...v, preset: name, base_url: p?.base || "", model: p?.model || "" }));
  }

  async function onBrowseFolder() {
    try {
      const picked = await open({ directory: true, multiple: false, title: "Select transcript folder (.vtt / .srt / .txt)" });
      if (typeof picked === "string") setLocal((v) => ({ ...v, dir: picked }));
    } catch (e) {
      setError(String(e));
    }
  }

  async function onIngest() {
    if (srcType === "local") {
      if (!local.dir.trim()) return setError("Please select a transcript folder first.");
      await runCmd("ingest_local", { req: { dir: local.dir.trim(), show: local.show.trim() } }, "Reading local transcript folder…");
    } else if (srcType === "rss") {
      if (!rss.url.trim()) return setError("Please enter an RSS feed URL first.");
      await runCmd("ingest_rss", { req: { url: rss.url.trim(), limit: numOr(rss.limit, 50) } }, "Fetching RSS feed & transcripts…");
    } else if (srcType === "apple") {
      if (!apple.url.trim()) return setError("Please enter an Apple Podcasts URL first.");
      await runCmd("ingest_apple", { req: { url: apple.url.trim(), country: apple.country.trim() || "us", limit: numOr(apple.limit, 50) } }, "Resolving Apple Podcasts feed & transcripts…");
    } else {
      if (!yt.channel.trim()) return setError("Please enter a YouTube video, playlist, or channel URL first.");
      await runCmd("ingest_youtube", {
        req: {
          channel: yt.channel.trim(), show: yt.show.trim(), limit: numOr(yt.limit, 120),
          workers: numOr(yt.workers, 6), lang: yt.lang.trim() || "en.*", proxy: yt.proxy.trim(),
          auto_proxy: !!yt.auto_proxy, yt_dlp: yt.yt_dlp.trim() || "yt-dlp",
        },
      }, "Downloading YouTube transcripts via yt-dlp…");
    }
  }

  async function onAnalyze() {
    if (!archive) return setError("Please ingest an archive first.");
    if (!provider.model.trim() || !provider.base_url.trim()) return setError("Base URL and model are required.");
    const res = await runCmd("analyze_archive", {
      req: {
        provider: providerPayload(),
        budget_tokens: numOr(adv.budget_tokens, 3600000),
        max_tokens: numOr(adv.max_tokens, 64000),
      },
    }, "Running whole-archive forensic analysis (this may take a few minutes)…");
    if (res) setTab("mind_changes");
  }

  async function onSummarize() {
    const res = await runCmd("summarize_episodes", {
      req: { provider: providerPayload(), budget_tokens: 900000, max_tokens: 24000 },
    }, "Summarizing cited episodes…");
    if (res?.view?.summary?.episodes?.length) setTab("summary");
  }

  async function onRag() {
    const res = await runCmd("run_rag", {
      req: {
        provider: providerPayload(),
        top_k: numOr(ragOpts.top_k, 8),
        chunk_chars: numOr(ragOpts.chunk_chars, 1200),
        max_tokens: numOr(ragOpts.max_tokens, 900),
        limit_queries: Number(ragOpts.limit_queries) > 0 ? Number(ragOpts.limit_queries) : 0,
      },
    }, "Running RAG ablation (multiple model calls)…");
    if (res?.view?.rag) setTab("rag");
  }

  async function onReset() {
    if (!window.confirm("Clear workspace (archive, report, summaries, RAG)? Files on disk will be deleted.")) return;
    await runCmd("reset_workspace", {}, "Clearing workspace…");
    setTab("mind_changes");
  }

  const tabs = view ? [
    { id: "mind_changes", label: "Mind changes", n: view.mind_changes?.length || 0 },
    { id: "abandoned_predictions", label: "Abandoned", n: view.abandoned_predictions?.length || 0 },
    { id: "phantom_debates", label: "Phantom debates", n: view.phantom_debates?.length || 0 },
    ...(view.summary?.episodes?.length ? [{ id: "summary", label: "Summaries", n: view.summary.episodes.length }] : []),
    ...(view.rag ? [{ id: "rag", label: "RAG ablation", n: view.rag.queries?.length || 0 }] : []),
  ] : [];

  return (
    <>
      <div className="lq-bg" aria-hidden="true">
        <i className="orb o1" /><i className="orb o2" /><i className="orb o3" /><i className="orb o4" /><i className="orb o5" />
      </div>
      <div className="wrap">
        <header className="topbar">
          <div className="wordmark">kikura<span>.</span></div>
          <div className="tag">workspace · local long-context studio</div>
        </header>

        {error && <div className="alert error"><b>Error:</b> {error}</div>}
        {notice && <div className="alert ok">{notice}</div>}
        {busy && (
          <div className="busybox">
            <div className="busybar">
              <span className="spinner" />
              <span className="busymsg">{progress?.message || busy}</span>
              <span className="secs">
                {progress?.current != null && progress?.total != null
                  ? `${progress.current}/${progress.total} · ${progress.percent ?? 0}% · `
                  : ""}
                {elapsed}s
              </span>
            </div>
            <div className="progress-track" role="progressbar" aria-valuenow={progress?.percent ?? undefined} aria-valuemin={0} aria-valuemax={100}>
              <div
                className={`progress-fill${progress?.percent == null ? " indeterminate" : ""}`}
                style={progress?.percent != null ? { width: `${progress.percent}%` } : undefined}
              />
            </div>
          </div>
        )}

        {logs.length > 0 && (
          <div className="logbox">
            <div className="loghead">
              <button type="button" className="logtoggle" onClick={() => setShowLogs((v) => !v)}>
                <IconChevron />
                <span>Activity log ({logs.length})</span>
              </button>
              <button type="button" className="logclear" onClick={() => setLogs([])} disabled={!!busy}>Clear</button>
            </div>
            {showLogs && (
              <div className="loglist" ref={logListRef}>
                {logs.map((entry, idx) => (
                  <div key={idx} className={`logline ${entry.kind}`}>
                    <span className="logts">{entry.time}</span>
                    <span className="logtxt">{entry.text}</span>
                  </div>
                ))}
              </div>
            )}
          </div>
        )}

        {state?.dir && (
          <div className="workspacebar">
            <span>Workspace: <code>{state.dir}</code></span>
            {archive && <button className="ghostbtn" disabled={!!busy} onClick={onReset}>Reset</button>}
          </div>
        )}

        {/* 1. Source */}
        <section className="card">
          <div className="stephead">
            <span className="step">1</span>
            <div>
              <h2>Archive source</h2>
              <div className="who">Local transcript folder, RSS feed, Apple Podcasts, or YouTube channel.</div>
            </div>
          </div>

          {archive && (
            <div className="archivebar">
              <div>
                <b>{archive.show}</b>
                <div className="archivemeta">
                  {archive.episodes} episodes · {archive.hours}h · {fmtNum(archive.tokens)} tokens
                  {archive.date_from || archive.date_to ? ` · ${archive.date_from || "?"} → ${archive.date_to || "?"}` : ""}
                </div>
              </div>
            </div>
          )}

          <div className="srctabs">
            {[["local", "Local folder"], ["rss", "RSS feed"], ["apple", "Apple Podcasts"], ["youtube", "YouTube"]].map(([id, label]) => (
              <button key={id} className={`pill${srcType === id ? " on" : ""}`} onClick={() => setSrcType(id)} type="button">{label}</button>
            ))}
          </div>

          {srcType === "local" && (
            <div className="formgrid">
              <label className="wide">Transcript folder (.vtt / .srt / .txt)
                <div className="row">
                  <input value={local.dir} onChange={(e) => setLocal({ ...local, dir: e.target.value })} placeholder="C:\transcripts\my-show" />
                  <button className="ghostbtn" type="button" onClick={onBrowseFolder}>Browse…</button>
                </div>
              </label>
              <label className="wide">Show name
                <input value={local.show} onChange={(e) => setLocal({ ...local, show: e.target.value })} placeholder="e.g. My Podcast" />
              </label>
            </div>
          )}

          {srcType === "rss" && (
            <div className="formgrid">
              <label className="wide">RSS feed URL (must include transcripts)
                <input value={rss.url} onChange={(e) => setRss({ ...rss, url: e.target.value })} placeholder="https://example.com/feed.xml" />
              </label>
              <label>Episode limit
                <input value={rss.limit} onChange={(e) => setRss({ ...rss, limit: e.target.value })} inputMode="numeric" />
              </label>
            </div>
          )}

          {srcType === "apple" && (
            <div className="formgrid">
              <label className="wide">Apple Podcasts URL
                <input value={apple.url} onChange={(e) => setApple({ ...apple, url: e.target.value })} placeholder="https://podcasts.apple.com/us/podcast/.../id123456" />
              </label>
              <label>Store country
                <input value={apple.country} onChange={(e) => setApple({ ...apple, country: e.target.value })} placeholder="us" />
              </label>
              <label>Episode limit
                <input value={apple.limit} onChange={(e) => setApple({ ...apple, limit: e.target.value })} inputMode="numeric" />
              </label>
            </div>
          )}

          {srcType === "youtube" && (
            <>
              <div className="formgrid">
                <label className="wide">YouTube video, playlist, or channel URL
                  <input value={yt.channel} onChange={(e) => setYt({ ...yt, channel: e.target.value })} placeholder="https://www.youtube.com/watch?v=... or https://www.youtube.com/@channel/videos" />
                </label>
                <label>Show name
                  <input value={yt.show} onChange={(e) => setYt({ ...yt, show: e.target.value })} placeholder="My Channel Archive" />
                </label>
                <label>Video limit
                  <input value={yt.limit} onChange={(e) => setYt({ ...yt, limit: e.target.value })} inputMode="numeric" />
                </label>
                <label>Workers
                  <input value={yt.workers} onChange={(e) => setYt({ ...yt, workers: e.target.value })} inputMode="numeric" />
                </label>
                <label>Subtitle language
                  <input value={yt.lang} onChange={(e) => setYt({ ...yt, lang: e.target.value })} placeholder="en.*" />
                </label>
                <label>Proxy (optional)
                  <input value={yt.proxy} onChange={(e) => setYt({ ...yt, proxy: e.target.value })} placeholder="http://host:port" />
                </label>
                <label>yt-dlp binary
                  <input value={yt.yt_dlp} onChange={(e) => setYt({ ...yt, yt_dlp: e.target.value })} placeholder="yt-dlp" />
                </label>
                <label className="check wide">
                  <input type="checkbox" checked={yt.auto_proxy} onChange={(e) => setYt({ ...yt, auto_proxy: e.target.checked })} />
                  Auto-fallback to public proxy pool if IP is bot-blocked (datacenter/VPS)
                </label>
              </div>
              <div className="hint">Requires <code>yt-dlp</code> installed and on PATH (or specify the binary path). Usually works directly on residential IPs.</div>
            </>
          )}

          <div className="actions">
            <button className="primary" disabled={!!busy} onClick={onIngest}>Ingest archive</button>
          </div>
        </section>

        {/* 2. Provider */}
        <section className="card">
          <div className="stephead">
            <span className="step">2</span>
            <div>
              <h2>Provider &amp; model</h2>
              <div className="who">OpenAI-compatible endpoint. API key stays in memory for this session only — never written to disk.</div>
            </div>
          </div>
          <div className="formgrid">
            <label>Preset
              <select value={provider.preset} onChange={(e) => onPresetChange(e.target.value)}>
                {Object.entries(PRESETS).map(([id, p]) => <option key={id} value={id}>{p.label}</option>)}
              </select>
            </label>
            <label>Model
              <input value={provider.model} onChange={(e) => setProvider({ ...provider, model: e.target.value })} placeholder="subq-savant-1.4" />
            </label>
            <label className="wide">Base URL
              <input value={provider.base_url} onChange={(e) => setProvider({ ...provider, base_url: e.target.value })} placeholder="https://api.example/v1" />
            </label>
            <label className="wide">API key
              <input type="password" autoComplete="off" value={provider.api_key} onChange={(e) => setProvider({ ...provider, api_key: e.target.value })} placeholder="sk-… (not saved)" />
            </label>
            <label>Reasoning effort
              <select value={provider.reasoning} onChange={(e) => setProvider({ ...provider, reasoning: e.target.value })}>
                <option value="none">none</option>
                <option value="low">low</option>
                <option value="medium">medium</option>
                <option value="high">high</option>
              </select>
            </label>
            <label className="check">
              <input type="checkbox" checked={provider.stream} onChange={(e) => setProvider({ ...provider, stream: e.target.checked })} />
              SSE streaming (recommended for large archives)
            </label>
          </div>
          <details className="adv">
            <summary>Advanced analysis limits</summary>
            <div className="formgrid">
              <label>Input token budget
                <input value={adv.budget_tokens} onChange={(e) => setAdv({ ...adv, budget_tokens: e.target.value })} inputMode="numeric" />
              </label>
              <label>Max output tokens
                <input value={adv.max_tokens} onChange={(e) => setAdv({ ...adv, max_tokens: e.target.value })} inputMode="numeric" />
              </label>
            </div>
          </details>
        </section>

        {/* 3. Analyze */}
        <section className="card">
          <div className="stephead">
            <span className="step">3</span>
            <div>
              <h2>Analyze &amp; verify</h2>
              <div className="who">Sends the entire archive in one request, then deterministically verifies every citation against raw transcripts.</div>
            </div>
          </div>
          <div className="actions">
            <button className="primary" disabled={!!busy || !archive} onClick={onAnalyze}>
              Run forensic analysis
            </button>
            {!archive && <span className="hint">Ingest an archive first in step 1.</span>}
          </div>
        </section>

        {view && (
          <section className="results" ref={resultsRef}>
            <div className="card runcard">
              <div className="runhead">
                <div>
                  <h2>{view.show}</h2>
                  <div className="who">{view.archive.episodes} episodes · {view.archive.hours}h · {fmtNum(view.archive.tokens)} archive tokens</div>
                </div>
                <div className="verif big">
                  <b>{view.verification.verified}/{view.verification.total}</b>
                  <span>citations verified</span>
                </div>
              </div>
              <div className="runline">
                <span><b>{view.run.model}</b> via {view.run.provider}</span>
                <span><b>{view.run.requests}</b> request{view.run.requests > 1 ? "s" : ""}</span>
                <span><b>{fmtNum(view.run.prompt_tokens || view.run.bundle_tokens)}</b> prompt tokens</span>
                <span><b>{fmtWall(view.run.elapsed_ms)}</b> wall</span>
              </div>
              <div className="actions">
                <button className="ghostbtn" disabled={!!busy} onClick={onSummarize}>Summarize cited videos</button>
                <button className="ghostbtn" disabled={!!busy} onClick={onRag}>Run RAG ablation</button>
              </div>
              <details className="adv">
                <summary>RAG ablation options</summary>
                <div className="formgrid four">
                  <label>Top K<input value={ragOpts.top_k} onChange={(e) => setRagOpts({ ...ragOpts, top_k: e.target.value })} inputMode="numeric" /></label>
                  <label>Chunk chars<input value={ragOpts.chunk_chars} onChange={(e) => setRagOpts({ ...ragOpts, chunk_chars: e.target.value })} inputMode="numeric" /></label>
                  <label>Max tokens<input value={ragOpts.max_tokens} onChange={(e) => setRagOpts({ ...ragOpts, max_tokens: e.target.value })} inputMode="numeric" /></label>
                  <label>Limit queries (0=all)<input value={ragOpts.limit_queries} onChange={(e) => setRagOpts({ ...ragOpts, limit_queries: e.target.value })} inputMode="numeric" /></label>
                </div>
                <div className="hint">RAG uses the provider, model, and API key currently configured in step 2.</div>
              </details>
            </div>

            <div className="tabs">
              {tabs.map((t) => (
                <button key={t.id} className={`tab${tab === t.id ? " active" : ""}`} onClick={() => setTab(t.id)}>
                  {t.label} <span className="n">{t.n}</span>
                </button>
              ))}
            </div>

            {tab === "mind_changes" && (
              (view.mind_changes || []).length ? view.mind_changes.map((m, i) => <MindCard key={i} m={m} />)
                : <div className="empty">No verified mind changes found.</div>
            )}
            {tab === "abandoned_predictions" && (
              (view.abandoned_predictions || []).length ? view.abandoned_predictions.map((a, i) => <AbandonedCard key={i} a={a} />)
                : <div className="empty">No abandoned predictions found.</div>
            )}
            {tab === "phantom_debates" && (
              (view.phantom_debates || []).length ? view.phantom_debates.map((d, i) => <DebateCard key={i} d={d} />)
                : <div className="empty">No phantom debates found.</div>
            )}
            {tab === "summary" && <SummaryPanel view={view} />}
            {tab === "rag" && <RagPanel view={view} />}
          </section>
        )}

        <footer className="footer">
          © 2026 Kikura · AGPL-3.0 licensed · local workspace
        </footer>
      </div>
    </>
  );
}

createRoot(document.getElementById("root")).render(<App />);

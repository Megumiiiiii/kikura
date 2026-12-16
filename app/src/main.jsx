import React, { useEffect, useMemo, useState } from "react";
import { createRoot } from "react-dom/client";
import "./styles.css";

function fmtTime(t) {
  if (t == null || isNaN(t)) return "";
  const s = Math.round(t);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${String(sec).padStart(2, "0")}` : `${m}:${String(sec).padStart(2, "0")}`;
}

function pct(x) {
  return `${Math.round((x || 0) * 100)}%`;
}

function fmtWall(ms) {
  const s = (ms || 0) / 1000;
  const total = Math.round(s);
  if (total >= 120) return `${Math.floor(total / 60)}m ${total % 60}s`;
  return `${s.toFixed(1)}s`;
}

function Verdict({ c }) {
  if (!c) return null;
  const ok = c.verified;
  const ratio = c.match_ratio != null ? ` ${Math.round(c.match_ratio * 100)}%` : "";
  return (
    <span className={`badge${ok ? "" : " bad"}`} title={ok ? "Quote matched verbatim against the raw transcript" : "Quote did not match the transcript"}>
      {ok ? `✓ verbatim${ratio}` : "✗ unverified"}
    </span>
  );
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
          <a className="tsbtn" href={c.time_url} target="_blank" rel="noreferrer">
            ▶ {fmtTime(c.t)}
          </a>
        ) : c.t != null ? (
          <span className="tsbtn">{fmtTime(c.t)}</span>
        ) : null}
        <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap", maxWidth: "36ch" }}>
          {c.episode_title || c.episode_id}
        </span>
        {c.episode_date ? <span>· {c.episode_date}</span> : null}
      </div>
    </div>
  );
}

function MindCard({ m }) {
  return (
    <div className="card">
      <h3>{m.topic}</h3>
      <div className="who">{m.person}</div>
      <Cite label="Before" c={m.before} tone="before" />
      <div className="arrow">↓</div>
      <Cite label="After" c={m.after} tone="after" />
      {m.summary && <p className="summary">{m.summary}</p>}
    </div>
  );
}

function AbandonedCard({ a }) {
  return (
    <div className="card">
      <h3>{a.prediction}</h3>
      <div className="who">made confidently, never revisited</div>
      <Cite label="Prediction" c={a.made_in} />
      {a.summary && <p className="summary">{a.summary}</p>}
    </div>
  );
}

function DebateCard({ d }) {
  return (
    <div className="card">
      <h3>{d.topic}</h3>
      <div className="who">two episodes, opposite sides, never in the same room</div>
      <div className="duel">
        <Cite label="Side A" c={d.a} />
        <Cite label="Side B" c={d.b} />
      </div>
      {d.summary && <p className="summary">{d.summary}</p>}
    </div>
  );
}

function RagPanel({ data }) {
  const rag = data.rag;
  const total = data.verification?.total || 0;
  const verified = data.verification?.verified || 0;
  const savantRate = total ? verified / total : 0;
  if (!rag) {
    return (
      <div className="card">
        <h3>RAG ablation</h3>
        <p className="summary">No chunked-RAG baseline recorded for this run yet.</p>
      </div>
    );
  }
  return (
    <>
      <div className="card">
        <h3>One request vs. chunked RAG</h3>
        <div className="who">
          Same archive, same questions. Savant sees everything in one pass ({data.archive.tokens.toLocaleString()} tokens);
          the baseline retrieves the top {rag.top_k} chunks of ~{rag.chunk_chars} chars with BM25 and answers from those with {rag.model}.
        </div>
        <div className="metrics">
          <div className="metric">
            <div className="k">Savant whole-archive</div>
            <div className="v">{pct(savantRate)}</div>
            <div className="d">
              {verified}/{total} quotes verbatim
            </div>
            <div className="bar ok">
              <i style={{ width: `${savantRate * 100}%` }} />
            </div>
          </div>
          <div className="metric">
            <div className="k">Chunked RAG</div>
            <div className="v">{pct(rag.avg_quote_recall)}</div>
            <div className="d">avg quote recall ({rag.queries.length} questions)</div>
            <div className="bar">
              <i style={{ width: `${(rag.avg_quote_recall || 0) * 100}%` }} />
            </div>
          </div>
          <div className="metric">
            <div className="k">RAG quote hits</div>
            <div className="v">{pct(rag.quote_hit_rate)}</div>
            <div className="d">≥ 60% of the quoted words recovered</div>
            <div className="bar">
              <i style={{ width: `${(rag.quote_hit_rate || 0) * 100}%` }} />
            </div>
          </div>
          <div className="metric">
            <div className="k">RAG episode hits</div>
            <div className="v">{pct(rag.episode_hit_rate)}</div>
            <div className="d">named the right episode</div>
            <div className="bar">
              <i style={{ width: `${(rag.episode_hit_rate || 0) * 100}%` }} />
            </div>
          </div>
        </div>
        <details>
          <summary>Show the {rag.queries.length} baseline answers</summary>
          <div style={{ marginTop: 8 }}>
            {rag.queries.map((q, i) => (
              <div className="qrow" key={i}>
                <div className="q">
                  {q.question} <span className="badge" style={{ marginLeft: 6 }}>quote recall {pct(q.quote_recall)}</span>
                </div>
                <div className="a">{q.answer}</div>
              </div>
            ))}
          </div>
        </details>
      </div>
    </>
  );
}

function SummaryPanel({ data }) {
  const sum = data.summary || {};
  const eps = sum.episodes || [];
  const [q, setQ] = useState("");
  const [open, setOpen] = useState(false);
  const filtered = useMemo(() => {
    const needle = q.trim().toLowerCase();
    if (!needle) return eps;
    return eps.filter(
      (e) =>
        (e.title || "").toLowerCase().includes(needle) ||
        (e.summary || "").toLowerCase().includes(needle) ||
        (e.date || "").includes(needle)
    );
  }, [q, eps]);
  return (
    <>
      {sum.overview && (
        <div className="card">
          <h3>Archive summary</h3>
          <div className="who">{eps.length} episodes · {data.archive.date_from} → {data.archive.date_to}</div>
          <p className={`summary summarytext${open ? "" : " clamp"}`}>{sum.overview}</p>
          <button className="morebtn" onClick={() => setOpen((v) => !v)}>
            {open ? "Show less ↑" : "Show more ↓"}
          </button>
        </div>
      )}
      <div className="filter">
        <input
          type="search"
          value={q}
          onChange={(e) => setQ(e.target.value)}
          placeholder={`Search ${eps.length} episode summaries…`}
          aria-label="Search episode summaries"
        />
        <span className="cnt">{filtered.length}/{eps.length}</span>
      </div>
      {filtered.length ? (
        filtered.map((e) => (
          <div className="card ep" key={e.episode_id}>
            <div className="ephead">
              {e.url ? (
                <a href={e.url} target="_blank" rel="noreferrer">
                  {e.title || e.episode_id}
                </a>
              ) : (
                <span>{e.title || e.episode_id}</span>
              )}
              <span className="epmeta">{e.date || ""}</span>
            </div>
            <p className="summary">{e.summary}</p>
          </div>
        ))
      ) : (
        <div className="empty">No episodes match “{q}”.</div>
      )}
    </>
  );
}

const TABS = ["summary", "mind_changes", "abandoned_predictions", "phantom_debates", "rag"];

function App() {
  const [data, setData] = useState(null);
  const [err, setErr] = useState(null);
  const [tab, setTab] = useState("summary");

  useEffect(() => {
    fetch("./showcase.json")
      .then((r) => {
        if (!r.ok) throw new Error(`HTTP ${r.status}`);
        return r.json();
      })
      .then(setData)
      .catch((e) => setErr(String(e)));
  }, []);

  const counts = useMemo(
    () => ({
      summary: data?.summary?.episodes?.length || 0,
      mind_changes: data?.mind_changes?.length || 0,
      abandoned_predictions: data?.abandoned_predictions?.length || 0,
      phantom_debates: data?.phantom_debates?.length || 0,
      rag: data?.rag?.queries?.length || 0,
    }),
    [data]
  );

  if (err) {
    return (
      <div className="wrap">
        <div className="empty">Could not load showcase.json: {err}</div>
      </div>
    );
  }
  if (!data) {
    return (
      <div className="wrap">
        <div className="empty">Loading Kikura…</div>
      </div>
    );
  }

  const labels = {
    summary: "Summary",
    mind_changes: "Mind changes",
    abandoned_predictions: "Abandoned predictions",
    phantom_debates: "Phantom debates",
    rag: "RAG ablation",
  };
  const v = data.verification || {};
  return (
    <div className="wrap">
      <div className="topbar">
        <div className="wordmark">
          kikura<span>.</span>
        </div>
        <div className="tag">whole-archive mind-change explorer</div>
      </div>

      <div className="hero">
        <h1>{data.show}</h1>
        <div className="sub">Whole archive in context. No RAG. Every quote verified.</div>
        <div className="chips">
          <span className="chip strong">
            {data.archive.episodes} episodes · {data.archive.hours}h
          </span>
          <span className="chip">{data.archive.tokens.toLocaleString()} archive tokens</span>
          <span className="chip">
            {data.archive.date_from} → {data.archive.date_to}
          </span>
          <span className="chip">{v.verified}/{v.total} citations verified</span>
        </div>
        <div className="runline">
          <span>
            <b>{data.run.model}</b> via {data.run.provider}
          </span>
          <span>
            <b>{data.run.requests}</b> Savant request{data.run.requests > 1 ? "s" : ""}
          </span>
          <span>
            <b>{(data.run.prompt_tokens || data.run.bundle_tokens).toLocaleString()}</b> prompt tokens
          </span>
          <span>
            <b>{fmtWall(data.run.elapsed_ms)}</b> wall
          </span>
        </div>
      </div>

      <div className="tabs">
        {TABS.map((t) => (
          <button
            key={t}
            className={`tab${tab === t ? " active" : ""}`}
            onClick={(e) => {
              setTab(t);
              e.currentTarget.scrollIntoView({ behavior: "smooth", inline: "nearest", block: "nearest" });
            }}
          >
            {labels[t]}
            <span className="n">{counts[t]}</span>
          </button>
        ))}
      </div>

      {tab === "summary" && <SummaryPanel data={data} />}

      {tab === "mind_changes" &&
        (data.mind_changes.length ? (
          data.mind_changes.map((m, i) => <MindCard key={i} m={m} />)
        ) : (
          <div className="empty">No mind changes found.</div>
        ))}

      {tab === "abandoned_predictions" &&
        (data.abandoned_predictions.length ? (
          data.abandoned_predictions.map((a, i) => <AbandonedCard key={i} a={a} />)
        ) : (
          <div className="empty">No abandoned predictions found.</div>
        ))}

      {tab === "phantom_debates" &&
        (data.phantom_debates.length ? (
          data.phantom_debates.map((d, i) => <DebateCard key={i} d={d} />)
        ) : (
          <div className="empty">No phantom debates found.</div>
        ))}

      {tab === "rag" && <RagPanel data={data} />}

      <div className="footer">
        <img className="mark" src="./kikura-icon-64.png" alt="" width="16" height="16" />
        <span>© 2026 Kikura · AGPL-3.0 licensed</span>
      </div>
    </div>
  );
}

createRoot(document.getElementById("root")).render(<App />);

import { useCallback, useEffect, useState } from "react";

import {
  getSaveAtlas,
  restoreSaveBranch,
  tagSaveBranch,
  type SaveAtlasNode,
  type SaveAtlasSnapshot,
} from "../api";
import { RU } from "../i18n/ru";

const QUICK_TAGS = ["НКР", "Цезарь", "Хаус", "Йес-Мен"] as const;

export function SaveAtlasView() {
  const [atlas, setAtlas] = useState<SaveAtlasSnapshot | null>(null);
  const [loading, setLoading] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [tagDrafts, setTagDrafts] = useState<Record<string, string>>({});
  const [restoreDrafts, setRestoreDrafts] = useState<Record<string, string>>({});
  const [busyId, setBusyId] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const snap = await getSaveAtlas();
      setAtlas(snap);
      setError(null);
    } catch (err: unknown) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const handleTag = async (node: SaveAtlasNode, explicitTag?: string) => {
    setBusyId(node.id);
    setNotice(null);
    try {
      const val = explicitTag ?? tagDrafts[node.id] ?? "";
      const updated = await tagSaveBranch(node.id, val.trim() || null);
      setAtlas(updated);
      setError(null);
    } catch (err: unknown) {
      setError(String(err));
    } finally {
      setBusyId(null);
    }
  };

  const handleRestore = async (node: SaveAtlasNode) => {
    const stem = (restoreDrafts[node.id] ?? "").trim();
    if (!stem) {
      return;
    }
    setBusyId(node.id);
    setNotice(null);
    try {
      const res = await restoreSaveBranch(node.id, stem);
      setNotice(RU.saves.restoredNotice(res.target_fos_path));
      setRestoreDrafts((prev) => ({ ...prev, [node.id]: "" }));
      setError(null);
      await load();
    } catch (err: unknown) {
      setError(String(err));
    } finally {
      setBusyId(null);
    }
  };

  const nodes = atlas?.nodes ?? [];

  return (
    <>
      <div className="page-header">
        <div>
          <h1 className="page-title">{RU.saves.heading}</h1>
          <p className="page-subtitle">{RU.saves.subtitle}</p>
        </div>
        <div className="btn-row">
          <span className="badge">
            {atlas ? `Бэкапов: ${atlas.backup_count} / 50` : "—"}
          </span>
          <button
            type="button"
            className="btn"
            disabled={loading}
            onClick={() => void load()}
          >
            {RU.saves.refreshBtn}
          </button>
        </div>
      </div>

      {error ? <div className="banner banner-err">{error}</div> : null}
      {notice ? <div className="banner banner-ok">{notice}</div> : null}

      <section className="panel">
        {loading && !atlas ? (
          <div className="muted">{RU.saves.loading}</div>
        ) : nodes.length === 0 ? (
          <div className="muted">{RU.saves.empty}</div>
        ) : (
          <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            {nodes.map((node) => {
              const depth = node.parent_id ? 1 : 0;
              return (
                <article
                  key={node.id}
                  className="panel"
                  style={{
                    marginLeft: depth * 22,
                    borderLeft: depth > 0 ? "3px solid var(--accent)" : undefined,
                  }}
                >
                  <div className="panel-header">
                    <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
                      {node.thumb_data_url ? (
                        <img
                          src={node.thumb_data_url}
                          alt={`${node.player_name} — ${node.location}`}
                          width={96}
                          height={54}
                          style={{
                            borderRadius: 4,
                            objectFit: "cover",
                            border: "1px solid var(--border)",
                          }}
                        />
                      ) : null}
                      <div>
                        <div style={{ fontWeight: 600 }}>
                          #{node.save_number} · {node.player_name} (ур.{" "}
                          {node.player_level}) — {node.location}
                        </div>
                        <div className="muted mono">
                          {node.filename} · {node.playtime}
                          {node.has_nvse_cosave ? " · + .nvse" : ""}
                        </div>
                      </div>
                    </div>
                    <div className="btn-row">
                      {node.branch_tag ? (
                        <span className="badge badge-ok">{node.branch_tag}</span>
                      ) : null}
                      <span className="badge">
                        {RU.saves.edgeLabel(node.edge_kind)}
                      </span>
                    </div>
                  </div>

                  <div
                    className="btn-row"
                    style={{ marginTop: 8, flexWrap: "wrap", gap: 6 }}
                  >
                    {QUICK_TAGS.map((qt) => (
                      <button
                        key={qt}
                        type="button"
                        className="btn btn-sm"
                        disabled={busyId === node.id}
                        onClick={() => void handleTag(node, qt)}
                      >
                        {qt}
                      </button>
                    ))}
                    <input
                      type="text"
                      className="input"
                      style={{ maxWidth: 210 }}
                      value={tagDrafts[node.id] ?? node.branch_tag ?? ""}
                      onChange={(e) =>
                        setTagDrafts((prev) => ({
                          ...prev,
                          [node.id]: e.target.value,
                        }))
                      }
                      placeholder={RU.saves.tagPlaceholder}
                    />
                    <button
                      type="button"
                      className="btn btn-sm"
                      disabled={busyId === node.id}
                      onClick={() => void handleTag(node)}
                    >
                      {RU.saves.saveTagBtn}
                    </button>
                  </div>

                  <div
                    className="btn-row"
                    style={{ marginTop: 8, flexWrap: "wrap", gap: 6 }}
                  >
                    <input
                      type="text"
                      className="input"
                      style={{ maxWidth: 250 }}
                      value={restoreDrafts[node.id] ?? ""}
                      onChange={(e) =>
                        setRestoreDrafts((prev) => ({
                          ...prev,
                          [node.id]: e.target.value,
                        }))
                      }
                      placeholder={RU.saves.restorePlaceholder}
                    />
                    <button
                      type="button"
                      className="btn btn-sm"
                      disabled={
                        busyId === node.id ||
                        !(restoreDrafts[node.id] ?? "").trim()
                      }
                      onClick={() => void handleRestore(node)}
                    >
                      {RU.saves.restoreBtn}
                    </button>
                  </div>
                </article>
              );
            })}
          </div>
        )}
      </section>
    </>
  );
}

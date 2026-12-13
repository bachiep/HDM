import React, { useCallback, useEffect, useMemo, useState } from "react";
import { Clock, Download, FolderOpen, Loader2 } from "lucide-react";
import type {
  AppSettings,
  DownloadCategory,
  IncomingBrowserDownload,
  Language,
  ProbeUrlResult,
  ThemeMode,
} from "../types";
import { DOWNLOAD_CATEGORIES } from "../types";
import { getTranslator, normalizeLanguage } from "../i18n";
import {
  extractFilenameFromUrl,
  formatBytes,
  normalizeCategory,
} from "../lib/format";
import {
  addDownload,
  closeCurrentWindow,
  getPendingPrompt,
  getSettings,
  openProgressWindow,
  pickDirectory,
  probeUrl,
  removePendingPrompt,
  setCurrentWindowTitle,
} from "../lib/tauri";

interface StandaloneConfirmWindowProps {
  promptId: string;
}

export const StandaloneConfirmWindow: React.FC<StandaloneConfirmWindowProps> = ({
  promptId,
}) => {
  const [settings, setSettings] = useState<AppSettings | null>(null);
  const [prompt, setPrompt] = useState<IncomingBrowserDownload | null>(null);
  const [filename, setFilename] = useState("");
  const [saveDir, setSaveDir] = useState("");
  const [category, setCategory] = useState<DownloadCategory>("Other");
  const [probing, setProbing] = useState(false);
  const [probe, setProbe] = useState<ProbeUrlResult | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const language: Language = normalizeLanguage(settings?.language);
  const theme: ThemeMode = settings?.theme === "dark" ? "dark" : "light";
  const t = useMemo(() => getTranslator(language), [language]);

  useEffect(() => {
    const root = document.documentElement;
    root.setAttribute("data-theme", theme);
    root.classList.toggle("dark", theme === "dark");
  }, [theme]);

  useEffect(() => {
    void setCurrentWindowTitle("Download File Info — HDM");
  }, []);

  useEffect(() => {
    let alive = true;
    (async () => {
      try {
        const [loadedSettings, loadedPrompt] = await Promise.all([
          getSettings(),
          getPendingPrompt(promptId),
        ]);
        if (!alive) return;
        setSettings(loadedSettings);
        setPrompt(loadedPrompt);
        setSaveDir(loadedSettings.defaultSaveDir || "");
        const fallbackName =
          (loadedPrompt.filename || "").trim() ||
          extractFilenameFromUrl(loadedPrompt.url);
        setFilename(fallbackName);
        setCategory(loadedPrompt.isMedia ? "Videos" : "Other");

        if (!loadedPrompt.isMedia) {
          setProbing(true);
          try {
            const res = await probeUrl(
              loadedPrompt.url,
              loadedPrompt.headers ?? undefined
            );
            if (!alive) return;
            setProbe(res);
            if (res.filename && !loadedPrompt.filename) {
              setFilename(res.filename);
            }
            setCategory(normalizeCategory(res.category));
          } catch {
            // Probe failure is non-fatal
          } finally {
            if (alive) setProbing(false);
          }
        }
      } catch (err) {
        if (!alive) return;
        setError(err instanceof Error ? err.message : String(err));
      }
    })();

    return () => {
      alive = false;
    };
  }, [promptId]);

  const handleCancel = useCallback(async () => {
    try {
      await removePendingPrompt(promptId);
    } catch {
      // Ignore cleanup errors
    }
    await closeCurrentWindow();
  }, [promptId]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        void handleCancel();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [handleCancel]);

  const handleBrowse = async () => {
    const picked = await pickDirectory(saveDir || undefined);
    if (picked) setSaveDir(picked);
  };

  const handleConfirm = async (startPaused: boolean) => {
    if (!prompt) return;
    setSubmitting(true);
    setError(null);
    try {
      const created = await addDownload({
        url: prompt.url,
        filename: filename.trim() || undefined,
        saveDir: saveDir.trim() || undefined,
        connections: settings?.defaultConnections ?? 8,
        category,
        useYtdlp: prompt.isMedia,
        headers: prompt.headers ?? undefined,
        startPaused,
      });
      if (!startPaused) {
        await openProgressWindow(created.id);
      }
      await removePendingPrompt(promptId);
      await closeCurrentWindow();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setSubmitting(false);
    }
  };

  return (
    <div className="idm-standalone-win">
      <div className="idm-standalone-body">
        {!prompt && !error ? (
          <div className="idm-standalone-loading">
            <Loader2 size={16} className="spin" />
            <span>Loading download info…</span>
          </div>
        ) : (
          <>
            <div className="idm-confirm-row">
              <label className="idm-confirm-label">URL</label>
              <div className="idm-prog-url" title={prompt?.url ?? ""}>
                {prompt?.url ?? "—"}
              </div>
            </div>

            <div className="idm-confirm-row-2">
              <div className="idm-confirm-row">
                <label className="idm-confirm-label" htmlFor="sc-category">
                  {t("categoryLabel")}
                </label>
                <select
                  id="sc-category"
                  className="idm-standalone-input"
                  value={category}
                  onChange={(e) => setCategory(e.target.value as DownloadCategory)}
                >
                  {DOWNLOAD_CATEGORIES.map((c) => (
                    <option key={c} value={c}>
                      {c}
                    </option>
                  ))}
                </select>
              </div>

              <div className="idm-confirm-row">
                <span className="idm-confirm-label">Size</span>
                <div className="idm-standalone-size tnum">
                  {probing ? (
                    <>
                      <Loader2 size={13} className="spin" />
                      <span>Probing…</span>
                    </>
                  ) : probe?.totalSize ? (
                    <span>
                      {formatBytes(probe.totalSize)} •{" "}
                      {probe.resumable ? t("resumable") : "1x"}
                    </span>
                  ) : prompt?.isMedia ? (
                    <span>yt-dlp Media</span>
                  ) : (
                    <span>{t("unknownSize")}</span>
                  )}
                </div>
              </div>
            </div>

            <div className="idm-confirm-row">
              <label className="idm-confirm-label" htmlFor="sc-filename">
                File
              </label>
              <input
                id="sc-filename"
                type="text"
                className="idm-standalone-input"
                value={filename}
                onChange={(e) => setFilename(e.target.value)}
              />
            </div>

            <div className="idm-confirm-row">
              <label className="idm-confirm-label" htmlFor="sc-savedir">
                Save As
              </label>
              <div className="input-with-btn">
                <input
                  id="sc-savedir"
                  type="text"
                  className="idm-standalone-input"
                  value={saveDir}
                  onChange={(e) => setSaveDir(e.target.value)}
                />
                <button
                  type="button"
                  className="idm-mini-btn"
                  onClick={handleBrowse}
                  title={t("browse")}
                >
                  <FolderOpen size={13} />
                </button>
              </div>
            </div>

            {error && <div className="dl-error-banner">{error}</div>}
          </>
        )}
      </div>

      <div className="idm-standalone-footer">
        <button
          type="button"
          className="idm-mini-btn"
          disabled={submitting || !prompt}
          onClick={() => void handleConfirm(true)}
        >
          <Clock size={13} /> Download Later
        </button>
        <div className="idm-standalone-footer-right">
          <button
            type="button"
            className="idm-mini-btn primary"
            disabled={submitting || !prompt}
            onClick={() => void handleConfirm(false)}
          >
            <Download size={13} /> {t("startDownload")}
          </button>
          <button
            type="button"
            className="idm-mini-btn"
            disabled={submitting}
            onClick={() => void handleCancel()}
          >
            {t("cancel")}
          </button>
        </div>
      </div>
    </div>
  );
};

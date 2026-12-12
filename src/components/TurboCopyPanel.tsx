import React, { useEffect, useState } from "react";
import {
  CheckCircle2,
  Cpu,
  FolderOpen,
  Gauge,
  HardDrive,
  Package,
  Play,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  Square,
  Usb,
  Zap,
} from "lucide-react";
import type {
  TurboBenchmarkResult,
  TurboCopyJob,
  TurboCopyMode,
  TurboCopyRequest,
} from "../types";
import type { TranslationKey } from "../i18n";
import { formatBytes, formatPercent, formatSpeed } from "../lib/format";
import { pickDirectory } from "../lib/tauri";

interface TurboCopyPanelProps {
  jobs: TurboCopyJob[];
  prefillSourceDir?: string | null;
  onStartJob: (req: TurboCopyRequest) => Promise<void>;
  onCancelJob: (id: string) => Promise<void>;
  onRunBenchmark: () => Promise<TurboBenchmarkResult>;
  t: (key: TranslationKey) => string;
}

interface ModeOption {
  id: TurboCopyMode;
  titleKey: TranslationKey;
  descKey: TranslationKey;
  icon: React.ReactNode;
}

const MODE_OPTIONS: ModeOption[] = [
  {
    id: "auto",
    titleKey: "turboModeAuto",
    descKey: "turboModeAutoDesc",
    icon: <Sparkles size={16} />,
  },
  {
    id: "ssd",
    titleKey: "turboModeSsd",
    descKey: "turboModeSsdDesc",
    icon: <HardDrive size={16} />,
  },
  {
    id: "removable",
    titleKey: "turboModeRemovable",
    descKey: "turboModeRemovableDesc",
    icon: <Usb size={16} />,
  },
  {
    id: "burst_tar",
    titleKey: "turboModeBurstTar",
    descKey: "turboModeBurstTarDesc",
    icon: <Package size={16} />,
  },
];

function isTurboJobActive(status: string): boolean {
  return (
    status === "scanning" ||
    status === "copying" ||
    status === "verifying" ||
    status === "running"
  );
}

function jobStatusKey(status: string): TranslationKey {
  switch (status) {
    case "scanning":
    case "copying":
    case "running":
      return "turboStatusRunning";
    case "verifying":
      return "statusVerifying";
    case "completed":
      return "turboStatusCompleted";
    case "cancelled":
      return "turboStatusCancelled";
    case "error":
      return "turboStatusError";
    default:
      return "turboStatusRunning";
  }
}

function jobStatusClass(status: string): string {
  switch (status) {
    case "scanning":
    case "copying":
    case "running":
      return "status-downloading";
    case "verifying":
      return "status-verifying";
    case "completed":
      return "status-completed";
    case "cancelled":
      return "status-paused";
    case "error":
      return "status-error";
    default:
      return "status-queued";
  }
}

export const TurboCopyPanel: React.FC<TurboCopyPanelProps> = ({
  jobs,
  prefillSourceDir,
  onStartJob,
  onCancelJob,
  onRunBenchmark,
  t,
}) => {
  const [sourceDir, setSourceDir] = useState(prefillSourceDir ?? "");
  const [destDir, setDestDir] = useState("");
  const [mode, setMode] = useState<TurboCopyMode>("auto");
  const [verifyHash, setVerifyHash] = useState(true);
  const [formError, setFormError] = useState<string | null>(null);
  const [starting, setStarting] = useState(false);

  const [benchRunning, setBenchRunning] = useState(false);
  const [benchResult, setBenchResult] = useState<TurboBenchmarkResult | null>(null);
  const [benchError, setBenchError] = useState<string | null>(null);

  useEffect(() => {
    if (prefillSourceDir) {
      setSourceDir(prefillSourceDir);
      setFormError(null);
    }
  }, [prefillSourceDir]);

  const handlePickSource = async () => {
    const picked = await pickDirectory(sourceDir || undefined);
    if (picked) {
      setSourceDir(picked);
      setFormError(null);
    }
  };

  const handlePickDest = async () => {
    const picked = await pickDirectory(destDir || undefined);
    if (picked) {
      setDestDir(picked);
      setFormError(null);
    }
  };

  const handleStart = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!sourceDir.trim() || !destDir.trim()) {
      setFormError(t("turboMissingDirs"));
      return;
    }
    setFormError(null);
    setStarting(true);
    try {
      await onStartJob({
        sourceDir: sourceDir.trim(),
        destDir: destDir.trim(),
        mode,
        verifyHash,
      });
    } catch (err) {
      setFormError(err instanceof Error ? err.message : String(err));
    } finally {
      setStarting(false);
    }
  };

  const handleBenchmark = async () => {
    setBenchRunning(true);
    setBenchError(null);
    try {
      const res = await onRunBenchmark();
      setBenchResult(res);
    } catch (err) {
      setBenchError(err instanceof Error ? err.message : String(err));
    } finally {
      setBenchRunning(false);
    }
  };

  return (
    <div className="turbo-panel">
      {/* Header Banner (Liquid Glass Functional Header) */}
      <div className="turbo-hero liquid-glass">
        <div className="turbo-hero-left">
          <div className="brand-mark" aria-hidden="true">
            <Zap size={18} strokeWidth={2.4} />
          </div>
          <div>
            <h1 className="turbo-hero-title">{t("turboTitle")}</h1>
            <p className="turbo-hero-sub">{t("turboSubtitle")}</p>
          </div>
        </div>
        <button
          type="button"
          className="btn"
          onClick={handleBenchmark}
          disabled={benchRunning}
        >
          <Gauge size={15} />
          <span>{benchRunning ? t("turboBenchRunning") : t("turboBenchRun")}</span>
        </button>
      </div>

      <div className="turbo-grid">
        {/* Transfer Config Card (Opaque / Tonal Content Layer) */}
        <form className="turbo-card" onSubmit={handleStart}>
          <div className="form-row-2">
            <div className="form-field">
              <label className="form-label" htmlFor="tc-source">
                {t("turboSourceDir")}
              </label>
              <div className="input-with-btn">
                <input
                  id="tc-source"
                  type="text"
                  className="form-input"
                  value={sourceDir}
                  onChange={(e) => setSourceDir(e.target.value)}
                  placeholder={t("turboSourcePlaceholder")}
                />
                <button type="button" className="btn" onClick={handlePickSource}>
                  <FolderOpen size={15} />
                  <span>{t("browse")}</span>
                </button>
              </div>
            </div>

            <div className="form-field">
              <label className="form-label" htmlFor="tc-dest">
                {t("turboDestDir")}
              </label>
              <div className="input-with-btn">
                <input
                  id="tc-dest"
                  type="text"
                  className="form-input"
                  value={destDir}
                  onChange={(e) => setDestDir(e.target.value)}
                  placeholder={t("turboDestPlaceholder")}
                />
                <button type="button" className="btn" onClick={handlePickDest}>
                  <FolderOpen size={15} />
                  <span>{t("browse")}</span>
                </button>
              </div>
            </div>
          </div>

          <div className="form-field">
            <span className="form-label">{t("turboModeLabel")}</span>
            <div className="mode-grid">
              {MODE_OPTIONS.map((opt) => {
                const active = mode === opt.id;
                return (
                  <button
                    key={opt.id}
                    type="button"
                    className={`mode-card ${active ? "active" : ""}`}
                    onClick={() => setMode(opt.id)}
                  >
                    <div className="mode-card-head">
                      {opt.icon}
                      <span>{t(opt.titleKey)}</span>
                    </div>
                    <span className="mode-card-desc">{t(opt.descKey)}</span>
                  </button>
                );
              })}
            </div>
          </div>

          <div className="turbo-form-footer">
            <div className="toggle-card" style={{ flex: 1 }}>
              <div className="toggle-info">
                <span className="toggle-title">{t("turboVerifyHash")}</span>
                <span className="toggle-desc">{t("turboVerifyHashHint")}</span>
              </div>
              <button
                type="button"
                role="switch"
                aria-checked={verifyHash}
                className={`switch ${verifyHash ? "on" : ""}`}
                onClick={() => setVerifyHash((v) => !v)}
              >
                <span className="switch-knob" />
              </button>
            </div>

            <button
              type="submit"
              className="btn btn-primary turbo-start-btn"
              disabled={starting}
            >
              <Play size={15} />
              <span>{t("turboStart")}</span>
            </button>
          </div>

          {formError && <div className="dl-error-banner">{formError}</div>}
        </form>

        {/* Benchmark Card (Opaque / Tonal Content Layer) */}
        <section className="turbo-card benchmark-card" aria-label={t("turboBenchTitle")}>
          <div className="inspector-section-title">
            <span>{t("turboBenchTitle")}</span>
            {benchResult && (
              <span
                className={`mini-pill ${
                  benchResult.verifiedOk ? "verified-ok" : "verified-fail"
                }`}
              >
                {benchResult.verifiedOk ? (
                  <>
                    <CheckCircle2 size={11} />
                    <span>{t("turboBenchVerifiedPass")}</span>
                  </>
                ) : (
                  <>
                    <ShieldAlert size={11} />
                    <span>{t("turboBenchVerifiedFail")}</span>
                  </>
                )}
              </span>
            )}
          </div>

          <p className="form-hint" style={{ margin: 0 }}>
            {t("turboBenchDesc")}
          </p>

          {benchError && <div className="dl-error-banner">{benchError}</div>}

          {benchResult ? (
            <div className="benchmark-compare tnum">
              <div className="bench-box">
                <span className="bench-label">{t("turboBenchSingle")}</span>
                <strong className="bench-time">{benchResult.singleThreadMs} ms</strong>
                <span className="bench-rate">
                  {benchResult.singleThreadMbPerSec.toFixed(2)} MB/s
                </span>
              </div>

              <div className="bench-box highlight">
                <span className="bench-label">{t("turboBenchTurbo")}</span>
                <strong className="bench-time">{benchResult.turboMs} ms</strong>
                <span className="bench-rate">
                  {benchResult.turboMbPerSec.toFixed(2)} MB/s
                </span>
              </div>

              <div className="bench-box speedup">
                <span className="bench-label">{t("turboBenchSpeedup")}</span>
                <strong className="bench-ratio">
                  {benchResult.speedupRatio.toFixed(2)}x
                </strong>
                <span className="bench-rate">
                  {benchResult.fileCount.toLocaleString()} •{" "}
                  {formatBytes(benchResult.totalBytes)}
                </span>
              </div>
            </div>
          ) : (
            <button
              type="button"
              className="btn"
              onClick={handleBenchmark}
              disabled={benchRunning}
              style={{ alignSelf: "flex-start" }}
            >
              <Gauge size={15} />
              <span>{benchRunning ? t("turboBenchRunning") : t("turboBenchRun")}</span>
            </button>
          )}
        </section>
      </div>

      {/* Live TurboCopy Jobs List */}
      <section className="turbo-jobs-section" aria-label={t("turboJobsTitle")}>
        <div className="inspector-section-title">
          <span>{t("turboJobsTitle")}</span>
          <span className="tnum">{jobs.length}</span>
        </div>

        {jobs.length === 0 ? (
          <div className="empty-state" style={{ minHeight: 140 }}>
            <p>{t("turboEmptyJobs")}</p>
          </div>
        ) : (
          <div className="turbo-jobs-list">
            {jobs.map((job) => {
              const pct =
                job.status === "completed"
                  ? 100
                  : job.totalBytes > 0
                    ? formatPercent(job.copiedBytes, job.totalBytes)
                    : job.totalFiles > 0
                      ? formatPercent(job.copiedFiles, job.totalFiles)
                      : 0;
              const isRunning = isTurboJobActive(job.status);

              return (
                <article key={job.id} className="turbo-card turbo-job-card">
                  <div className="dl-card-top">
                    <div className="dl-title-col">
                      <div className="dl-filename-row">
                        <span className="dl-filename kv-mono" title={job.sourceDir}>
                          {job.sourceDir} → {job.destDir}
                        </span>
                        <span className={`status-badge ${jobStatusClass(job.status)}`}>
                          {t(jobStatusKey(job.status))}
                        </span>
                        <span className="mini-pill">{job.mode}</span>
                        {job.verifyHash && job.verifiedCount > 0 && (
                          <span className="mini-pill verified-ok tnum">
                            <ShieldCheck size={11} />
                            <span>
                              {t("turboVerifiedBadge")} ({job.verifiedCount.toLocaleString()})
                            </span>
                          </span>
                        )}
                      </div>
                    </div>

                    {isRunning && (
                      <button
                        type="button"
                        className="btn btn-danger"
                        onClick={() => void onCancelJob(job.id)}
                      >
                        <Square size={13} />
                        <span>{t("turboCancel")}</span>
                      </button>
                    )}
                  </div>

                  <div className="chunk-bar-grid">
                    <div className="chunk-seg-track">
                      <div
                        className={`chunk-seg-fill ${
                          job.status === "completed"
                            ? "seg-done"
                            : job.status === "error"
                              ? "seg-error"
                              : job.status === "cancelled"
                                ? "seg-paused"
                                : "seg-active"
                        }`}
                        style={{ width: `${pct}%` }}
                      />
                    </div>
                  </div>

                  <div className="turbo-job-metrics tnum">
                    <div className="speed-metric">
                      <span className="speed-metric-label">{t("turboFilesLabel")}</span>
                      <span className="speed-metric-value">
                        {job.copiedFiles.toLocaleString()} /{" "}
                        {job.totalFiles.toLocaleString()}
                      </span>
                    </div>
                    <div className="speed-metric">
                      <span className="speed-metric-label">{t("turboBytesLabel")}</span>
                      <span className="speed-metric-value">
                        {formatBytes(job.copiedBytes)} / {formatBytes(job.totalBytes)}
                      </span>
                    </div>
                    <div className="speed-metric">
                      <span className="speed-metric-label">{t("turboSpeedLabel")}</span>
                      <span className="speed-metric-value accent">
                        {formatSpeed(job.speedBytesPerSec)}
                      </span>
                    </div>
                    <div className="speed-metric">
                      <span className="speed-metric-label">
                        {t("turboFilesPerSecLabel")}
                      </span>
                      <span className="speed-metric-value">
                        {Math.round(job.filesPerSec).toLocaleString()}/s
                      </span>
                    </div>
                    <div className="speed-metric">
                      <span className="speed-metric-label">
                        <Cpu size={12} style={{ verticalAlign: "-1px" }} />{" "}
                        {t("turboThreadsLabel")}
                      </span>
                      <span className="speed-metric-value">
                        {job.readerThreads}
                        {t("turboReaders")} / {job.writerThreads}
                        {t("turboWriters")}
                      </span>
                    </div>
                  </div>

                  {job.error && <div className="dl-error-banner">{job.error}</div>}
                </article>
              );
            })}
          </div>
        )}
      </section>
    </div>
  );
};

import React, { useEffect, useRef, useState } from "react";
import { ChevronDown, ChevronRight, Link2, X } from "lucide-react";
import type { TranslationKey } from "../i18n";
import { isMediaPlatformUrl, isValidHttpUrl } from "../lib/format";
import { getClipboardUrl, openConfirmWindow } from "../lib/tauri";

interface AddDownloadModalProps {
  open: boolean;
  initialUrl?: string;
  onClose: () => void;
  t: (key: TranslationKey) => string;
}

function encodeBasicAuthUtf8(username: string, password: string): string {
  const bytes = new TextEncoder().encode(`${username}:${password}`);
  let binary = "";
  for (let i = 0; i < bytes.length; i += 1) {
    binary += String.fromCharCode(bytes[i]);
  }
  return `Basic ${btoa(binary)}`;
}

export const AddDownloadModal: React.FC<AddDownloadModalProps> = ({
  open,
  initialUrl = "",
  onClose,
  t,
}) => {
  const [url, setUrl] = useState(initialUrl);
  const [useAuth, setUseAuth] = useState(false);
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const urlInputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!open) return;
    let active = true;

    setUrl(initialUrl);
    setUseAuth(false);
    setUsername("");
    setPassword("");
    setError(null);
    setSubmitting(false);

    if (!initialUrl.trim()) {
      void getClipboardUrl()
        .then((clipUrl) => {
          if (active && clipUrl) {
            setUrl((prev) => (prev.trim() ? prev : clipUrl));
          }
        })
        .catch(() => {});
    }

    window.setTimeout(() => {
      if (active) {
        urlInputRef.current?.focus();
        urlInputRef.current?.select();
      }
    }, 10);

    return () => {
      active = false;
    };
  }, [open, initialUrl]);

  if (!open) return null;

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = url.trim();
    if (!isValidHttpUrl(trimmed)) {
      setError(t("invalidUrlError"));
      return;
    }

    setError(null);
    setSubmitting(true);
    try {
      const headers: Record<string, string> | null =
        useAuth && username.trim()
          ? { Authorization: encodeBasicAuthUtf8(username.trim(), password) }
          : null;

      await openConfirmWindow({
        url: trimmed,
        headers,
        isMedia: isMediaPlatformUrl(trimmed),
      });
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setSubmitting(false);
    }
  };

  return (
    <div className="modal-backdrop" onMouseDown={onClose}>
      <div
        className="modal-panel idm-add-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="add-modal-title"
        onMouseDown={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <h2 id="add-modal-title" className="modal-title">
            <Link2 size={17} />
            <span>{t("addAddressTitle")}</span>
          </h2>
          <button
            type="button"
            className="icon-action"
            onClick={onClose}
            aria-label={t("cancel")}
          >
            <X size={16} />
          </button>
        </div>

        <form onSubmit={handleSubmit}>
          <div className="modal-body">
            <div className="form-field">
              <label className="form-label" htmlFor="add-url-input">
                {t("fieldUrlShort")}
              </label>
              <input
                ref={urlInputRef}
                id="add-url-input"
                type="url"
                className="form-input"
                value={url}
                onChange={(e) => {
                  setUrl(e.target.value);
                  if (error) setError(null);
                }}
                placeholder={t("urlPlaceholder")}
                autoFocus
                required
              />
              {error && <span className="form-error">{error}</span>}
            </div>

            <div className="idm-auth-section">
              <button
                type="button"
                className="idm-auth-toggle"
                onClick={() => setUseAuth((v) => !v)}
                aria-expanded={useAuth}
              >
                {useAuth ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
                <span>{t("useAuthorization")}</span>
              </button>

              {useAuth && (
                <div className="form-row-2 idm-auth-fields">
                  <div className="form-field">
                    <label className="form-label" htmlFor="add-auth-user">
                      {t("authUsername")}
                    </label>
                    <input
                      id="add-auth-user"
                      type="text"
                      className="form-input"
                      value={username}
                      onChange={(e) => setUsername(e.target.value)}
                      autoComplete="username"
                    />
                  </div>
                  <div className="form-field">
                    <label className="form-label" htmlFor="add-auth-pass">
                      {t("authPassword")}
                    </label>
                    <input
                      id="add-auth-pass"
                      type="password"
                      className="form-input"
                      value={password}
                      onChange={(e) => setPassword(e.target.value)}
                      autoComplete="current-password"
                    />
                  </div>
                </div>
              )}
            </div>
          </div>

          <div className="modal-footer">
            <button type="button" className="btn" onClick={onClose}>
              {t("cancel")}
            </button>
            <button type="submit" className="btn btn-primary" disabled={submitting}>
              <span>{t("okLabel")}</span>
            </button>
          </div>
        </form>
      </div>
    </div>
  );
};

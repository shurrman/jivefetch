import { useI18n, type TranslationKey } from "./i18n";
import type { ComponentUpdate } from "./types";

interface UpdatePillProps {
  label: string;
  update: ComponentUpdate;
  fallbackVersion: string;
  onUpdate: () => void;
  onRetry: () => void;
}

const stateTitleKeys: Record<ComponentUpdate["state"], TranslationKey> = {
  checking: "updateChecking",
  current: "updateCurrent",
  available: "updateAvailable",
  updating: "updatingAction",
  updated: "updateUpdated",
  unavailable: "updateUnavailable",
  error: "updateFailed",
};

const errorTitleKeys: Record<string, TranslationKey> = {
  updateBusy: "updateBusy",
  updateUnavailable: "updateUnavailable",
  updateFailed: "updateFailed",
  updateTimedOut: "updateTimedOut",
  updateInvalidMetadata: "updateInvalidMetadata",
};

export function UpdatePill({ label, update, fallbackVersion, onUpdate, onRetry }: UpdatePillProps) {
  const { t } = useI18n();
  const version = update.currentVersion ?? fallbackVersion;
  const errorTitle = update.errorCode && errorTitleKeys[update.errorCode]
    ? t(errorTitleKeys[update.errorCode])
    : t(stateTitleKeys[update.state]);

  return (
    <span className="update-pill" data-update-state={update.state} title={errorTitle}>
      <span>{label} <strong>{version}</strong></span>
      {update.state === "available" ? (
        <button className="update-pill-action" type="button" onClick={onUpdate}>
          {t("updateAction")}
        </button>
      ) : null}
      {update.state === "updating" ? (
        <button className="update-pill-action" type="button" disabled>
          {t("updatingAction")}
        </button>
      ) : null}
      {update.state === "error" ? (
        <button className="update-pill-retry" type="button" onClick={onRetry}>
          {t("retryUpdate")}
        </button>
      ) : null}
    </span>
  );
}

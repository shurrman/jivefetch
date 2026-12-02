// @vitest-environment jsdom

import "@testing-library/jest-dom/vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { I18nProvider } from "./i18n";
import type { ComponentUpdate, UpdateState } from "./types";
import { UpdatePill } from "./UpdatePill";
import { confirmApplicationUpdate, confirmEngineUpdate } from "./updateFlow";

function update(state: UpdateState): ComponentUpdate {
  return {
    component: "ytDlp",
    state,
    currentVersion: "2026.11.23",
    latestVersion: state === "available" ? "2026.12.01" : "2026.11.23",
    provider: "homebrew",
    canAutoUpdate: state === "available",
    errorCode: state === "error" ? "updateFailed" : null,
  };
}

function renderPill(
  state: UpdateState,
  options: { language?: "en" | "ru" | "zh-CN"; onUpdate?: () => void; onRetry?: () => void } = {},
) {
  window.localStorage.setItem("jivefetch.language", options.language ?? "en");
  render(
    <I18nProvider>
      <UpdatePill
        label="yt-dlp"
        update={update(state)}
        fallbackVersion="2026.11.23"
        onUpdate={options.onUpdate ?? vi.fn()}
        onRetry={options.onRetry ?? vi.fn()}
      />
    </I18nProvider>,
  );
}

describe("UpdatePill", () => {
  beforeEach(() => window.localStorage.clear());
  afterEach(cleanup);

  it.each(["checking", "current", "updated", "unavailable"] as const)(
    "does not offer an update while %s",
    (state) => {
      renderPill(state);
      expect(screen.queryByRole("button", { name: /update/i })).not.toBeInTheDocument();
    },
  );

  it("offers the green update action only for a known newer version", () => {
    const onUpdate = vi.fn();
    renderPill("available", { onUpdate });
    fireEvent.click(screen.getByRole("button", { name: "Update" }));
    expect(onUpdate).toHaveBeenCalledOnce();
  });

  it("disables the action while updating", () => {
    renderPill("updating");
    expect(screen.getByRole("button", { name: "Updating…" })).toBeDisabled();
  });

  it("offers retry after a failed check", () => {
    const onRetry = vi.fn();
    renderPill("error", { onRetry });
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(onRetry).toHaveBeenCalledOnce();
  });

  it.each([
    ["en", "Update"],
    ["ru", "Обновить"],
    ["zh-CN", "更新"],
  ] as const)("localizes the action for %s", (language, label) => {
    renderPill("available", { language });
    expect(screen.getByRole("button", { name: label })).toBeInTheDocument();
  });

  it("warns that a private GitHub release may appear as 404 before opening it", async () => {
    const confirm = vi.fn().mockResolvedValue(true);
    const openRelease = vi.fn().mockResolvedValue(undefined);
    await confirmApplicationUpdate({ ...update("available"), component: "jiveFetch" }, confirm, openRelease, {
      question: "Open the private GitHub release? GitHub may show 404 when signed out.",
      title: "JiveFetch update",
    });
    expect(confirm).toHaveBeenCalledWith(expect.stringContaining("404"), "JiveFetch update");
    expect(openRelease).toHaveBeenCalledWith("2026.12.01");
  });

  it("requires a Homebrew no-rollback confirmation and a separate restart choice", async () => {
    const confirm = vi.fn().mockResolvedValueOnce(true).mockResolvedValueOnce(true);
    const install = vi.fn().mockResolvedValue({ ...update("updated"), currentVersion: "2026.12.01" });
    const restart = vi.fn().mockResolvedValue(undefined);
    await confirmEngineUpdate(update("available"), confirm, install, restart, {
      question: "Update with Homebrew? JiveFetch cannot roll back package-manager changes.",
      title: "Update yt-dlp",
      restartQuestion: "Restart JiveFetch now?",
      restartTitle: "Update complete",
    });
    expect(confirm.mock.calls[0][0]).toMatch(/Homebrew.*cannot roll back/i);
    expect(confirm.mock.calls[1][0]).toBe("Restart JiveFetch now?");
    expect(install).toHaveBeenCalledWith("ytDlp");
    expect(restart).toHaveBeenCalledOnce();
  });
});

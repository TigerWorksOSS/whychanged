// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { cleanup, render, screen, fireEvent } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { App } from "./App";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const db = vi.mocked(invoke);
const run = { id: 1, label: "npm", exit: 0, time: 12345, duration: 130 };
const data = {
  selected: 1,
  projects: [
    { id: 1, path: "/atlas", count: 3 },
    { id: 2, path: "/other", count: 0 },
  ],
  runs: [
    { ...run, id: 3, exit: 1, baseline: 1 },
    { ...run, id: 2, label: "cargo" },
    run,
  ],
};
const state = {
  platform: "macOS",
  directory: ".",
  environment: ["NODE_ENV"],
  files: ["package.json"],
  runtimes: { node: "v20" },
  diagnostics: {},
};
beforeEach(() => {
  vi.stubGlobal("matchMedia", () => ({
    matches: false,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
  }));
  HTMLElement.prototype.scrollTo = vi.fn();
  db.mockReset().mockResolvedValueOnce(data);
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  localStorage.clear();
});
const click = async (name: string | RegExp) =>
  fireEvent.click(await screen.findByRole("button", { name }));
it("opens the matching baseline and reverses the comparison", async () => {
  db.mockResolvedValue({
    before: state,
    after: state,
    changes: [
      {
        item: "NODE_ENV",
        category: "environment",
        before: "previous",
        after: "fingerprint changed",
      },
    ],
  });
  render(<App />);
  await click(/Investigate/);
  await screen.findByText("fingerprint changed");
  expect(db).toHaveBeenLastCalledWith("history", {
    project: 1,
    run: 3,
    before: 1,
  });
  await click("Swap runs");
  expect(db).toHaveBeenLastCalledWith("history", {
    project: 1,
    run: 1,
    before: 3,
  });
  await click(/Back to Dashboard/);
  await screen.findByText("Recent commands");
});
it("filters by command, result and run ID and opens a snapshot", async () => {
  db.mockResolvedValue({ after: state });
  render(<App />);
  await click("History");
  const input = await screen.findByLabelText("Search history");
  fireEvent.change(input, { target: { value: "CARGO" } });
  expect(screen.queryByText("npm")).toBeNull();
  fireEvent.change(screen.getByLabelText("Result"), {
    target: { value: "Failed" },
  });
  await screen.findByText(/No matching/);
  fireEvent.change(input, { target: { value: "#3" } });
  await click(/npm/);
  await screen.findByText("NODE_ENV");
  expect(db).toHaveBeenLastCalledWith("history", {
    project: 1,
    run: 3,
    before: null,
  });
});
it("clears old commands on switching to an empty project", async () => {
  db.mockResolvedValue({ ...data, selected: 2, runs: [] });
  render(<App />);
  await screen.findByText("Recent commands");
  fireEvent.change(screen.getByLabelText("Project"), {
    target: { value: "2" },
  });
  await screen.findByText("No runs recorded");
  expect(screen.queryByText("npm")).toBeNull();
});
it("recovers after a failed open and switches theme", async () => {
  db.mockReset().mockRejectedValueOnce("Busy").mockResolvedValueOnce(data);
  render(<App />);
  await click("Retry");
  await screen.findByText("Recent commands");
  await click("Settings");
  await click("Dark");
  expect(document.documentElement.dataset.theme).toBe("Dark");
});

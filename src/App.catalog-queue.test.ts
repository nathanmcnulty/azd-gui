import { cleanup, fireEvent, render, screen, within } from "@testing-library/svelte";
import { afterEach, expect, it, vi } from "vitest";
import App from "./App.svelte";

afterEach(() => { cleanup(); window.localStorage.clear(); });

it("opens pinned catalog choices one at a time, pauses, then routes PIM to its planner", async () => {
  render(App);
  await fireEvent.click(await screen.findByRole("button", { name: "Browse catalog" }));
  await fireEvent.click(screen.getByRole("checkbox", { name: "Queue MyWorkID" }));
  await fireEvent.click(screen.getByRole("checkbox", { name: "Queue Selected-role PIM pilot" }));
  const queue = () => within(screen.getByRole("region", { name: "Catalog queue" }));
  const next = () => queue().getByRole("button", { name: "Configure next template" });
  expect(queue().getAllByRole("listitem").map((row) => row.textContent)).toEqual([
    expect.stringContaining("MyWorkID"), expect.stringContaining("Selected-role PIM pilot")
  ]);
  await fireEvent.input(queue().getByLabelText("Shared Log Analytics workspace resource ID"), { target: { value: "wrong" } });
  expect(next()).toBeDisabled();
  await fireEvent.input(queue().getByLabelText("Shared Log Analytics workspace resource ID"), { target: { value: "" } });
  await fireEvent.click(next());
  expect(await screen.findByRole("heading", { name: "Choose source" })).toBeVisible();
  expect(screen.queryByRole("button", { name: /Open existing project/ })).not.toBeInTheDocument();
  await fireEvent.click(screen.getByRole("button", { name: "Return to catalog queue" }));
  expect(queue().getAllByRole("listitem")).toHaveLength(2);
  await fireEvent.click(next());
  await fireEvent.click(screen.getByRole("button", { name: "Mark template done and return" }));
  expect(queue().getAllByRole("listitem")).toHaveLength(1);
  await fireEvent.click(next());
  expect(await screen.findByRole("heading", { name: "Selected-role PIM pilot" })).toBeVisible();
  await fireEvent.click(screen.getByRole("button", { name: "Return to catalog queue" }));
  await fireEvent.click(queue().getByRole("button", { name: "Remove Selected-role PIM pilot from queue" }));
  expect(screen.queryByRole("region", { name: "Catalog queue" })).not.toBeInTheDocument();
  await fireEvent.click(screen.getByRole("checkbox", { name: "Queue MyWorkID" }));
  await fireEvent.click(queue().getByRole("button", { name: "Clear queue" }));
  expect(screen.getByRole("checkbox", { name: "Queue MyWorkID" })).not.toBeChecked();
});

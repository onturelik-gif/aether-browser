import "$styles/global.css";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { render } from "vitest-browser-svelte";
import { flushSync } from "svelte";
import { tabs } from "$domain/tabs";
import { getTabParent, recordTabLineage } from "$features/tabs/lib/tab-lineage.svelte";
import { surface } from "$domain/surface";
import { revision, tabFixture } from "$shared/testing/fixtures";
import { emitNativeEvent } from "$shared/testing/native-events";
import type { SidebarNodeView, TabView } from "$shared/ipc/bindings";
import TopBar from "../TopBar.svelte";

const native = vi.hoisted(() => ({
  mute: vi.fn(),
  close: vi.fn(),
  move: vi.fn(),
  menu: vi.fn(),
  run: vi.fn(),
}));
vi.mock("$domain/webext", async (original) => {
  const { webext } = await original<typeof import("$domain/webext")>();
  return { webext: { ...webext, isAvailable: () => true } };
});

vi.mock("$shared/ipc/bindings", async () => {
  const { mockBindings } = await import("$shared/testing/bindings");
  return mockBindings({
    tabsBootstrap: async () => {},
    runCommand: native.run,
    tabMenuPopup: native.menu,
    sidebarSetHidden: async () => {},
    profilesGet: async () => ({ status: "ok", data: null }),
    tabSetMuted: native.mute,
    tabsClose: native.close,
    tabsSetEssential: native.move,
    tabDragOver: async () => {},
  });
});

let version = 0;
function project(all: TabView[], active: string, nodes?: SidebarNodeView[]) {
  emitNativeEvent("itemsChanged", {
    projection_revision: revision(++version),
    profile: null,
    spaces: [],
    active_space_id: null,
    nodes:
      nodes ??
      all.map((tab) => ({
        id: tab.id,
        parent_id: null,
        section: "today",
        kind: { type: "tab", tab_id: tab.id },
      })),
    tabs: all,
    active,
    split_group: null,
  });
  flushSync();
}

test.each([720, 1900])("store button stays between tabs and favorites at %ipx", async (width) => {
  await page.viewport(width, 500);
  const tab = tabFixture({
    id: "store",
    projection_revision: revision(version + 1),
    url: "https://chromewebstore.google.com/detail/test/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  });
  const favorite = tabFixture({
    id: "favorite",
    title: "Saved page",
    projection_revision: revision(version + 1),
  });
  project([favorite, tab], tab.id, [
    {
      id: favorite.id,
      parent_id: null,
      section: "favorites",
      kind: { type: "tab", tab_id: favorite.id },
    },
    { id: tab.id, parent_id: null, section: "today", kind: { type: "tab", tab_id: tab.id } },
  ]);
  const screen = await render(TopBar, { onSelect: vi.fn(), onSettings: vi.fn() });
  await frames();
  const rect = (selector: string) =>
    screen.container.querySelector(selector)!.getBoundingClientRect();
  const button = rect("[data-extension-store-install]");
  const field = rect(".address-field");
  const row = rect(".topbar-nav-row");
  expect(button.width).toBeGreaterThan(0);
  expect(button.left).toBeGreaterThanOrEqual(field.right);
  expect(button.right).toBeLessThanOrEqual(rect(".topbar-address").right + 1);
  expect(row.height).toBeLessThanOrEqual(36);
  for (const control of [button, field]) {
    expect(control.top).toBeGreaterThanOrEqual(row.top);
    expect(control.bottom).toBeLessThanOrEqual(row.bottom);
    expect(control.top).toBeGreaterThanOrEqual(rect(".topbar-tabs-row").bottom);
    expect(control.bottom).toBeLessThanOrEqual(rect(".topbar-bookmarks-row").top);
  }
  await screen.unmount();
});

function manyTabs() {
  return Array.from({ length: 40 }, (_, i) =>
    tabFixture({
      id: `tab-${i}`,
      projection_revision: revision(version + 1),
      title: `Tab ${i}: a very long title that must truncate before any controls disappear`,
      url: `https://site${i}.example/`,
      audio: { muted: false, can_mute: true },
    }),
  );
}

beforeEach(async () => {
  vi.clearAllMocks();
  native.run.mockResolvedValue({ accepted: true, operation_id: null });
  native.menu.mockResolvedValue(true);
  native.mute.mockResolvedValue({ accepted: true, operation_id: null });
  native.close.mockResolvedValue({ accepted: true, operation_id: null });
  native.move.mockResolvedValue({ accepted: true, operation_id: null });
  localStorage.setItem("aether.topbar.pinned", "true");
  await tabs.init();
});

afterEach(() => {
  tabs.dispose();
  surface.dispose();
  document.documentElement.removeAttribute("data-theme");
  document.documentElement.removeAttribute("dir");
  localStorage.removeItem("aether.topbar.pinned");
});

const frames = async () => {
  for (let i = 0; i < 4; i++) await new Promise(requestAnimationFrame);
};

for (const theme of ["light", "dark"]) {
  for (const width of [480, 800, 1280]) {
    test(`${theme} at ${width}px: titles yield to fixed, separate controls`, async () => {
      await page.viewport(width, 500);
      document.documentElement.dataset.theme = theme;
      project(manyTabs(), "tab-0");
      const screen = await render(TopBar, { onSelect: vi.fn(), onSettings: vi.fn() });
      await frames();
      const strip = screen.container.querySelector<HTMLElement>(".topbar-tab-strip")!;
      expect(strip.scrollWidth).toBeGreaterThan(strip.clientWidth);
      expect(getComputedStyle(strip).overflowX).toBe("auto");
      const rows = [...strip.querySelectorAll<HTMLElement>(".topbar-tab")];
      expect(rows).toHaveLength(40);
      for (const row of rows) {
        const box = row.getBoundingClientRect();
        expect(box.width).toBeGreaterThanOrEqual(128);
        const title = row.querySelector<HTMLElement>(".topbar-tab-title")!;
        expect(title.scrollWidth).toBeGreaterThan(title.clientWidth);
        expect(getComputedStyle(title).textOverflow).toBe("ellipsis");
        const icon = row.querySelector(".topbar-tab-icon")!.getBoundingClientRect();
        expect(icon.width).toBeGreaterThanOrEqual(15);
        const audio = row.querySelector<HTMLButtonElement>(".topbar-tab-audio")!;
        const close = row.querySelector<HTMLButtonElement>(".topbar-tab-close")!;
        for (const control of [audio, close]) {
          const rect = control.getBoundingClientRect();
          expect(rect.width).toBe(24);
          expect(rect.height).toBe(24);
          expect(rect.left).toBeGreaterThanOrEqual(box.left);
          expect(rect.right).toBeLessThanOrEqual(box.right);
          expect(getComputedStyle(control).opacity).toBe("1");
          expect(getComputedStyle(control).visibility).toBe("visible");
          expect(control.title).toBeTruthy();
          expect(control.getAttribute("aria-label")).toBeTruthy();
        }
        expect(audio.getBoundingClientRect().right).toBeLessThan(
          close.getBoundingClientRect().left,
        );
        expect(title.getBoundingClientRect().right).toBeLessThanOrEqual(
          audio.getBoundingClientRect().left,
        );
      }
      const active = rows[0]!;
      const inactive = rows[1]!;
      const geometry = () =>
        rows.map((row) => ({ start: row.offsetLeft, width: row.getBoundingClientRect().width }));
      const before = geometry();
      const background = getComputedStyle(active).backgroundColor;
      expect(background).not.toBe(getComputedStyle(inactive).backgroundColor);
      expect(getComputedStyle(active, "::after").height).toBe("3px");
      await page.getByRole("tab").nth(1).hover();
      await expect
        .poll(() => getComputedStyle(inactive).backgroundColor)
        .not.toBe("rgba(0, 0, 0, 0)");
      expect(getComputedStyle(inactive).backgroundColor).not.toBe(background);
      expect(geometry()).toEqual(before);
      project(manyTabs(), "tab-1");
      await frames();
      expect(rows.map((row) => row.getBoundingClientRect().width)).toEqual(
        before.map((rect) => rect.width),
      );
    });
  }
}

test("active and inactive audio controls submit mute/unmute without selecting or closing", async () => {
  await page.viewport(900, 500);
  const all = manyTabs();
  project(all, "tab-0");
  const onSelect = vi.fn();
  const screen = await render(TopBar, { onSelect, onSettings: vi.fn() });
  for (const id of ["tab-0", "tab-1"]) {
    const audio = screen.container.querySelector<HTMLButtonElement>(
      `[data-topbar-tab="${id}"] .topbar-tab-audio`,
    )!;
    await page.getByRole("button", { name: "Mute tab", exact: true }).first().click();
    await expect.poll(() => native.mute.mock.calls.at(-1)).toEqual([id, true]);
    expect(audio.getAttribute("aria-pressed")).toBe("false");
    const index = all.findIndex((tab) => tab.id === id);
    all[index] = {
      ...all[index]!,
      projection_revision: revision(version + 1),
      audio: { muted: true, can_mute: true },
    };
    project([...all], "tab-0");
    expect(audio.getAttribute("aria-pressed")).toBe("true");
    await page.getByRole("button", { name: "Unmute tab", exact: true }).last().click();
    await expect.poll(() => native.mute.mock.calls.at(-1)).toEqual([id, false]);
  }
  expect(onSelect).not.toHaveBeenCalled();
  expect(native.close).not.toHaveBeenCalled();
  expect(tabs.activeId()).toBe("tab-0");
});

test("keyboard audio and close activation do not bubble into tab selection", async () => {
  await page.viewport(900, 500);
  project(manyTabs(), "tab-0");
  const onSelect = vi.fn();
  const screen = await render(TopBar, { onSelect, onSettings: vi.fn() });
  const row = screen.container.querySelector('[data-topbar-tab="tab-1"]')!;
  row.querySelector<HTMLButtonElement>(".topbar-tab-audio")!.focus();
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => native.mute.mock.calls.at(-1)).toEqual(["tab-1", true]);
  row.querySelector<HTMLButtonElement>(".topbar-tab-close")!.focus();
  await userEvent.keyboard(" ");
  await expect.poll(() => native.close.mock.calls.at(-1)).toEqual(["tab-1"]);
  expect(onSelect).not.toHaveBeenCalled();
  expect(tabs.activeId()).toBe("tab-0");
});

function groupedTabs() {
  const all = manyTabs().slice(0, 2);
  project(all, "tab-0", [
    { id: "folder", parent_id: null, section: "today", kind: { type: "folder", name: "Docs" } },
    ...all.map((tab): SidebarNodeView => ({
      id: tab.id,
      parent_id: "folder",
      section: "today",
      kind: { type: "tab", tab_id: tab.id },
    })),
  ]);
}

test("a group-only strip offers other and following tabs on the exact menu target", async () => {
  groupedTabs();
  const screen = await render(TopBar, { onSelect: vi.fn(), onSettings: vi.fn() });
  for (const id of ["tab-0", "tab-1"]) {
    const row = screen.container.querySelector(`[data-topbar-tab="${id}"]`)!;
    row.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, clientX: 42, clientY: 12 }));
    expect(native.menu).toHaveBeenLastCalledWith(
      id,
      42,
      12,
      expect.objectContaining({
        others: true,
        below: id === "tab-0",
        in_group: true,
      }),
    );
  }
});

test("a confirmed ungroup does not recreate the group from opener history", async () => {
  recordTabLineage("tab-0", "tab-1");
  groupedTabs();
  const screen = await render(TopBar, { onSelect: vi.fn(), onSettings: vi.fn() });
  expect(getTabParent("tab-1")).toBe("tab-0");
  project(manyTabs().slice(0, 2), "tab-0");
  expect(getTabParent("tab-1")).toBeUndefined();
  expect(screen.container.querySelector(".topbar-group-chip")).toBeNull();
});

for (const zone of ["before", "inside", "last", "outside", "self", "address"]) {
  test(`dragging a member to the group boundary: ${zone}`, async () => {
    await page.viewport(1000, 500);
    groupedTabs();
    const screen = await render(TopBar, { onSelect: vi.fn(), onSettings: vi.fn() });
    await frames();
    const chip = screen.container.querySelector(".topbar-group-chip")!.getBoundingClientRect();
    const row = screen.container.querySelector('[data-topbar-tab="tab-0"]')!;
    const from = row.getBoundingClientRect();
    const last = screen.container
      .querySelector('[data-topbar-tab="tab-1"]')!
      .getBoundingClientRect();
    const x = {
      before: chip.left + 3,
      inside: chip.left + chip.width / 2,
      last: last.right - 28,
      outside: last.right - 3,
      self: from.left + 65,
      address: last.left + 5,
    }[zone]!;
    for (const type of ["pointerdown", "pointermove", "pointerup"]) {
      row.dispatchEvent(
        new PointerEvent(type, {
          bubbles: true,
          pointerId: 1,
          button: 0,
          isPrimary: true,
          clientX: type === "pointerdown" ? from.left + 30 : x,
          clientY: from.top + (zone === "address" && type !== "pointerdown" ? 48 : 15),
        }),
      );
      flushSync();
    }
    if (zone === "self" || zone === "address") {
      expect(native.move).not.toHaveBeenCalled();
      expect(native.run.mock.calls.some(([id]) => id.startsWith("tab.groupAdd="))).toBe(false);
    } else if (zone === "inside" || zone === "last") {
      expect(native.run).toHaveBeenCalledWith("tab.groupAdd=tab-0|folder");
      expect(native.move).not.toHaveBeenCalled();
    } else {
      expect(native.move).toHaveBeenCalledWith("tab-0", false, zone === "before" ? "folder" : null);
    }
  });
}

test("horizontal dragging submits a reorder without duplicating presentation sentinels", async () => {
  await page.viewport(900, 500);
  project(manyTabs(), "tab-0");
  const screen = await render(TopBar, { onSelect: vi.fn(), onSettings: vi.fn() });
  await frames();
  const row = screen.container.querySelector<HTMLElement>('[data-topbar-tab="tab-0"]')!;
  const from = row.getBoundingClientRect();
  const to = screen.container.querySelector('[data-topbar-tab="tab-2"]')!.getBoundingClientRect();
  const init = { bubbles: true, pointerId: 1, button: 0, isPrimary: true };
  row.dispatchEvent(
    new PointerEvent("pointerdown", { ...init, clientX: from.left + 25, clientY: from.top + 16 }),
  );
  row.dispatchEvent(
    new PointerEvent("pointermove", { ...init, clientX: to.left + 10, clientY: to.top + 16 }),
  );
  flushSync();
  expect(screen.container.querySelectorAll('[data-zephium-tab-id="tab-0"]')).toHaveLength(1);
  row.dispatchEvent(
    new PointerEvent("pointerup", { ...init, clientX: to.left + 10, clientY: to.top + 16 }),
  );
  await expect.poll(() => native.move.mock.calls).toEqual([["tab-0", false, "tab-2"]]);
  expect(tabs.activeId()).toBe("tab-0");
});

test("resizing keeps the active tab's controls reachable and its marker and keyboard focus visible", async () => {
  await page.viewport(1280, 500);
  project(manyTabs(), "tab-0");
  const screen = await render(TopBar, { onSelect: vi.fn(), onSettings: vi.fn() });
  const active = screen.container.querySelector<HTMLElement>('[data-topbar-tab="tab-0"]')!;
  for (const width of [1280, 480, 800]) {
    await page.viewport(width, 500);
    await frames();
    for (const selector of [".topbar-tab-audio", ".topbar-tab-close"]) {
      const control = active.querySelector<HTMLButtonElement>(selector)!;
      control.focus();
      await userEvent.keyboard("{Tab}{Shift>}{Tab}{/Shift}");
      expect(document.activeElement).toBe(control);
      expect(getComputedStyle(control).outlineStyle).toBe("solid");
      const rect = control.getBoundingClientRect();
      expect(
        document
          .elementFromPoint(rect.left + rect.width / 2, rect.top + rect.height / 2)
          ?.closest("button"),
      ).toBe(control);
    }
    const marker = getComputedStyle(active, "::after");
    expect(marker.height).toBe("3px");
    expect(marker.backgroundColor).not.toBe("rgba(0, 0, 0, 0)");
    if (window.matchMedia("(forced-colors: active)").matches) {
      expect(getComputedStyle(active).outlineStyle).toBe("solid");
      expect(getComputedStyle(active).outlineOffset).toBe("-2px");
      expect(marker.forcedColorAdjust).toBe("none");
    }
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      expect(Number.parseFloat(getComputedStyle(active).transitionDuration)).toBeLessThan(0.001);
    }
  }
});

for (const direction of ["ltr", "rtl"]) {
  test(`${direction}: selection reveals the active tab; background insertion preserves focus and scroll`, async () => {
    await page.viewport(800, 500);
    document.documentElement.dir = direction;
    const all = manyTabs();
    project(all, "tab-0");
    const screen = await render(TopBar, { onSelect: vi.fn(), onSettings: vi.fn() });
    await frames();
    const strip = screen.container.querySelector<HTMLElement>(".topbar-tab-strip")!;
    project(all, "tab-30");
    await frames();
    const active = strip.querySelector<HTMLElement>('[data-topbar-tab="tab-30"]')!;
    const bounds = strip.getBoundingClientRect();
    expect(active.getBoundingClientRect().left).toBeGreaterThanOrEqual(bounds.left - 1);
    expect(active.getBoundingClientRect().right).toBeLessThanOrEqual(bounds.right + 1);
    active.querySelector<HTMLButtonElement>(".topbar-tab-audio")!.focus();
    await frames();
    const focus = document.activeElement;
    const offset = strip.scrollLeft;
    all.push(
      tabFixture({ id: "background", title: "Background", url: "https://background.example/" }),
    );
    project(all, "tab-30");
    await frames();
    expect(tabs.activeId()).toBe("tab-30");
    expect(document.activeElement).toBe(focus);
    expect(strip.scrollLeft).toBe(offset);
    expect(strip.querySelectorAll('[data-zephium-tab-id="background"]')).toHaveLength(1);
  });
}

test("few tabs share equal width without scroll arrows", async () => {
  await page.viewport(1280, 500);
  const few = [
    tabFixture({ id: "t1", title: "Alpha Docs", url: "https://alpha.example/" }),
    tabFixture({ id: "t2", title: "Beta Board", url: "https://beta.example/" }),
    tabFixture({ id: "t3", title: "Gamma Music", url: "https://gamma.example/" }),
  ];
  project(few, "t1");
  const screen = await render(TopBar, { onSelect: vi.fn(), onSettings: vi.fn() });
  await frames();
  expect(screen.container.querySelectorAll(".topbar-strip-scroll")).toHaveLength(0);
  const widths = Array.from(screen.container.querySelectorAll<HTMLElement>(".topbar-tab")).map(
    (el) => Math.round(el.getBoundingClientRect().width),
  );
  expect(widths).toEqual([widths[0], widths[0], widths[0]]);
});

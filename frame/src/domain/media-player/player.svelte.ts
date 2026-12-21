import type { MediaPlayerAction, MediaPlayerView } from "$shared/ipc/bindings";
import { commands } from "$shared/ipc/bindings";
import { events } from "$shared/ipc/native-events";
import { settle } from "$domain/operations";
import { tabs, ZERO_PROJECTION_REVISION } from "$domain/tabs";

type Held = { view: MediaPlayerView; at: number; retained?: boolean };

let held = $state.raw<Held | null>(null);
let owner = $state<string | null>(null);
let revision = ZERO_PROJECTION_REVISION;
let dismissedTabId: string | null = null;
let lifecycle = 0;
let initializing: Promise<void> | null = null;
let unlisten: (() => void) | null = null;

function current(): Held | null {
  // The media and tab snapshots cross to chrome independently. Do not show,
  // or act on, a card until both name the same profile.
  if (!owner || owner !== tabs.profile()?.id || !held) return null;
  const { tab_id } = held.view;
  if (tabs.activeId() === tab_id || tabs.inSplit(tab_id)) return null;
  if (held.retained && !tabs.tabs().some((tab) => tab.id === tab_id)) return null;
  return held;
}

/** The sidebar's player, or null while there is none. */
export const view = () => current()?.view ?? null;

/**
 * Where playback is at `now` (a `performance.now()` time): native sends the
 * position as of each change, and it runs on from there while playing.
 */
export function position(now: number): number {
  const player = current();
  if (!player) return 0;
  const { view, at } = player;
  const from = view.position ?? 0;
  const moving = view.playing && !view.waiting;
  const ran = moving ? Math.max(0, (now - at) / 1000) * (view.rate ?? 1) : 0;
  return view.duration == null ? from + ran : Math.min(view.duration, from + ran);
}

export function init(): Promise<void> {
  if (initializing) return initializing;
  const generation = ++lifecycle;
  initializing = events.mediaPlayerChanged
    .listen((event) => {
      const update = event.payload;
      if (
        generation !== lifecycle ||
        !update ||
        !/^[0-9a-f]{32}$/u.test(update.projection_revision) ||
        update.projection_revision <= revision
      ) return;
      revision = update.projection_revision;
      if (owner !== update.profile_id) {
        owner = update.profile_id;
        held = null;
        dismissedTabId = null;
      }
      if (!owner) return;

      const player = update.player;
      if (player) {
        if (dismissedTabId === player.tab_id && !player.playing) return;
        dismissedTabId = null;
        held = { view: player, at: performance.now() };
      } else if (held) {
        // Keep the last card through a brief pause only while its own tab
        // remains in this profile's visible list of tabs.
        held = {
          view: { ...held.view, playing: false },
          at: performance.now(),
          retained: true,
        };
      }
    })
    .then((stop) => {
      if (generation === lifecycle) unlisten = stop;
      else stop();
    });
  return initializing;
}

export function dispose() {
  lifecycle += 1;
  initializing = null;
  unlisten?.();
  unlisten = null;
  held = null;
  owner = null;
  revision = ZERO_PROJECTION_REVISION;
  dismissedTabId = null;
}

function act(action: MediaPlayerAction) {
  const id = view()?.tab_id;
  if (id) void settle(commands.mediaPlayer(id, action));
}

export const play = () => act({ kind: "play" });
export const pause = () => act({ kind: "pause" });
export const seek = (seconds: number) => act({ kind: "seek", seconds });
export const setVolume = (level: number) => act({ kind: "set_volume", level });
export const pictureInPicture = () => act({ kind: "picture_in_picture" });
export const setMuted = (muted: boolean) => {
  const player = view();
  if (player?.can_mute) void tabs.setMuted(player.tab_id, muted);
};
/** Puts the player away until its tab plays something else. */
export const close = () => {
  const player = view();
  if (!player) return;
  dismissedTabId = player.tab_id;
  act({ kind: "close" });
  held = null;
};
/** Brings the player's tab to front, in its own space. */
export const show = () => act({ kind: "show" });

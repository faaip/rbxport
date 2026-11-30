/**
 * The Devices tree's sticks and what their own libraries hold.
 *
 * A stick's libraries are read the first time it is opened and kept; they
 * are read again after an edit to them, and whenever the device list
 * changes (an export, a stick plugged in or out), since either can have
 * rewritten them. A stick that is gone is forgotten. Nothing is polled.
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { getBackend } from "@/ipc/client";
import type { Device, DeviceFormat, DeviceLibrary, DevicePlaylistEdit, DevicePlaylistEditResult, TreeNode } from "@/ipc/types";
import { withDeviceLibraries } from "@/lib/deviceLibrary";
import { deviceNodes, devicePath } from "@/lib/devices";

export interface DeviceLibraries {
  /** The Devices section: each stick, and under an opened one its libraries. */
  nodes: TreeNode[];
  /** A stick was opened: read its libraries, once. */
  expand: (node: TreeNode) => void;
  /**
   * Changes one library's playlists on a stick, then reads the stick again.
   * Rejects with the backend's reason, having changed nothing. `expected`
   * is the `stickIdOf(path)` the caller took when the user acted, before
   * any question: another stick at the path is refused.
   */
  edit: (path: string, format: DeviceFormat, edit: DevicePlaylistEdit, expected: string | undefined) => Promise<DevicePlaylistEditResult>;
  refresh: (path: string) => Promise<void>;
  /**
   * The `stickId` of the stick whose libraries the tree shows at `path`, as
   * it was when they were read: what a write acting on that tree expects to
   * find there (docs/plans/sync-safety.md §1). Undefined before a read.
   */
  stickIdOf: (path: string) => string | undefined;
  /** Bumped after every edit, so a view of a stick's library opens again. */
  revision: number;
}

export function useDeviceLibraries(devices: readonly Device[]): DeviceLibraries {
  const [loaded, setLoaded] = useState<ReadonlyMap<string, readonly DeviceLibrary[]>>(() => new Map());
  const [revision, setRevision] = useState(0);
  // Sticks asked for and not yet answered, so a double-click on a twisty
  // does not read the same stick twice.
  const pending = useRef<Set<string>>(new Set());
  const known = useRef(loaded);
  useEffect(() => {
    known.current = loaded;
  }, [loaded]);

  // The stick each tree was read from, by path (see `stickIdOf`).
  const listedDevices = useRef(devices);
  listedDevices.current = devices;
  const readFrom = useRef(new Map<string, string>());
  const read = useCallback(async (path: string) => {
    pending.current.add(path);
    const stickId = listedDevices.current.find((d) => d.path === path)?.stickId ?? "";
    const backend = await getBackend();
    let found: readonly DeviceLibrary[] = [];
    try {
      found = await backend.deviceLibraries(path);
    } catch {
      // Unreadable, or gone: a stick with nothing under it, as the Explorer
      // shows a folder it may not open.
    }
    pending.current.delete(path);
    // Recorded with the tree it describes, when that tree is shown.
    readFrom.current.set(path, stickId);
    setLoaded((current) => new Map(current).set(path, found));
  }, []);

  const expand = useCallback(
    (node: TreeNode) => {
      const path = devicePath(node.id);
      if (path === null || known.current.has(path) || pending.current.has(path)) return;
      void read(path);
    },
    [read],
  );

  // A stick that left is forgotten; one still here is read again, since the
  // list changes when an export has just rewritten it.
  useEffect(() => {
    const present = new Set(devices.map((d) => d.path));
    setLoaded((current) => {
      const kept = new Map([...current].filter(([path]) => present.has(path)));
      return kept.size === current.size ? current : kept;
    });
    for (const path of readFrom.current.keys()) if (!present.has(path)) readFrom.current.delete(path);
    for (const path of known.current.keys()) {
      if (present.has(path) && !pending.current.has(path)) void read(path);
    }
  }, [devices, read]);

  const stickIdOf = useCallback((path: string) => readFrom.current.get(path), []);
  const edit = useCallback(
    async (path: string, format: DeviceFormat, change: DevicePlaylistEdit, expected: string | undefined) => {
      const backend = await getBackend();
      const result = await backend.devicePlaylistEdit(path, format, change, expected);
      if (result.changed > 0) {
        await read(path);
        setRevision((r) => r + 1);
      }
      return result;
    },
    [read],
  );

  const refresh = useCallback(async (path: string) => {
    await read(path);
    setRevision((revision) => revision + 1);
  }, [read]);

  const nodes = useMemo(() => withDeviceLibraries(deviceNodes(devices), loaded), [devices, loaded]);

  return useMemo(() => ({ nodes, expand, edit, refresh, stickIdOf, revision }), [nodes, expand, edit, refresh, stickIdOf, revision]);
}

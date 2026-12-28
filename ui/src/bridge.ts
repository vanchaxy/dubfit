// The only way the front end talks to the core: `api_call` runs one MCP
// tool (as the user) or an `app_*` call in the desktop host; events arrive
// as `api-event` (jobs, history, approvals).

import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';

export const inApp = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

export class CallError extends Error {
  kind: string;
  constructor(message: string, kind: string) {
    super(message);
    this.kind = kind;
  }
}

export async function call<T = any>(tool: string, args: Record<string, unknown> = {}): Promise<T> {
  if (!inApp) throw new CallError('Not running inside Dub Fitter', 'not_available');
  try {
    return (await invoke('api_call', { tool, args })) as T;
  } catch (e: any) {
    throw new CallError(e?.error ?? String(e), e?.kind ?? 'failed');
  }
}

export type ApiEvent =
  | { type: 'job'; event: { event: string; record?: any; id?: number; fraction?: number; message?: string; detail?: any } }
  | { type: 'head'; project: string; head: number }
  | { type: 'approval_requested'; approval: any }
  | { type: 'approval_resolved'; approval: any };

export function onApiEvent(f: (e: ApiEvent) => void): Promise<UnlistenFn> {
  if (!inApp) return Promise.resolve(() => {});
  return listen<ApiEvent>('api-event', (e) => f(e.payload));
}

/** Native file pickers (the host runs them). */
export async function pickFiles(kind: 'base' | 'sources'): Promise<string[]> {
  if (!inApp) return [];
  return (await invoke('pick_files', { kind })) as string[];
}

export async function pickProject(save: boolean): Promise<string | null> {
  if (!inApp) return null;
  return (await invoke('pick_project', { save })) as string | null;
}

/** Native pickers for Season and Settings: a file, a folder, several
 * files, or a season file to open or create. */
export async function pickPath(kind: 'file' | 'folder' | 'files' | 'mkv' | 'open_any' | 'installer' | 'season_open' | 'season_save' | 'save_zip' | 'save_text' | 'image' | 'font' | 'chapters' | 'save_chapters', title?: string, name?: string): Promise<string[]> {
  if (!inApp) return [];
  return (await invoke('pick_path', { kind, title, name })) as string[];
}

/** Files dropped on the window. */
export async function onFileDrop(f: (paths: string[]) => void): Promise<UnlistenFn> {
  if (!inApp) return () => {};
  const { getCurrentWebview } = await import('@tauri-apps/api/webview');
  return getCurrentWebview().onDragDropEvent((e) => {
    if (e.payload.type === 'drop') f(e.payload.paths);
  });
}

export async function copyText(t: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(t);
  } catch {
    /* clipboard unavailable: nothing to do */
  }
}

/** Smoke test: tell the host a scenario has rendered. */
export async function smokeReady(tag: string): Promise<void> {
  if (inApp) await invoke('smoke_ready', { tag });
}

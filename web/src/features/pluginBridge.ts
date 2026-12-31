// Pure validation helpers for the sandboxed plugin iframe postMessage bridge.
export type PluginBridgeAction =
  | { kind: 'ready' }
  | {
      kind: 'rpc';
      requestId: string;
      method: string;
      payload: unknown;
      hostId?: string;
    };

export interface ParsePluginBridgeOptions {
  sourceMatches: boolean;
  pluginId: string;
  data: unknown;
  seen: Set<string>;
  maxBytes?: number;
}

const MAX_MESSAGE_BYTES = 64 * 1024;

export function parsePluginBridgeMessage(opts: ParsePluginBridgeOptions): PluginBridgeAction | null {
  if (!opts.sourceMatches) return null;
  const data = opts.data as Record<string, unknown> | null;
  if (!data || typeof data !== 'object') return null;
  if (data.source !== 'rspanel-plugin' || data.pluginId !== opts.pluginId) return null;
  let bytes = 0;
  try {
    bytes = JSON.stringify(data).length;
  } catch {
    return null;
  }
  if (bytes > (opts.maxBytes ?? MAX_MESSAGE_BYTES)) return null;
  if (data.kind === 'ready') return { kind: 'ready' };
  if (data.kind !== 'rpc') return null;
  const requestId = typeof data.requestId === 'string' ? data.requestId : '';
  const method = typeof data.method === 'string' ? data.method.trim() : '';
  if (!requestId || requestId.length > 128 || !method || method.length > 128) return null;
  if (opts.seen.has(requestId)) return null;
  if (opts.seen.size > 1000) opts.seen.clear();
  opts.seen.add(requestId);
  let hostId: string | undefined;
  if (data.host_id !== undefined && data.host_id !== null) {
    if (
      typeof data.host_id !== 'string' ||
      data.host_id.length > 128 ||
      [...data.host_id].some((ch) => ch.charCodeAt(0) < 0x20 || ch.charCodeAt(0) === 0x7f)
    ) {
      return null;
    }
    hostId = data.host_id || undefined;
  }
  return {
    kind: 'rpc',
    requestId,
    method,
    payload: data.payload ?? {},
    hostId,
  };
}

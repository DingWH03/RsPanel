import { describe, expect, it } from 'vitest';
import { parsePluginBridgeMessage } from './pluginBridge';

const pluginId = 'com.example.hello';

function rpc(extra: Record<string, unknown> = {}) {
  return {
    source: 'rspanel-plugin',
    pluginId,
    kind: 'rpc',
    requestId: 'req-1',
    method: 'ping',
    payload: {},
    ...extra,
  };
}

describe('parsePluginBridgeMessage', () => {
  it('accepts valid RPC and ready messages only from the iframe window', () => {
    const seen = new Set<string>();
    expect(parsePluginBridgeMessage({ sourceMatches: false, pluginId, data: rpc(), seen })).toBeNull();
    expect(parsePluginBridgeMessage({ sourceMatches: true, pluginId, data: { source: 'rspanel-plugin', pluginId, kind: 'ready' }, seen }))
      .toEqual({ kind: 'ready' });
    const parsed = parsePluginBridgeMessage({ sourceMatches: true, pluginId, data: rpc({ host_id: 'local' }), seen });
    expect(parsed).toEqual({ kind: 'rpc', requestId: 'req-1', method: 'ping', payload: {}, hostId: 'local' });
  });

  it('rejects forged plugin id, source, malformed messages and oversized payloads', () => {
    const seen = new Set<string>();
    expect(parsePluginBridgeMessage({ sourceMatches: true, pluginId, data: rpc({ pluginId: 'other' }), seen })).toBeNull();
    expect(parsePluginBridgeMessage({ sourceMatches: true, pluginId, data: rpc({ source: 'evil' }), seen })).toBeNull();
    expect(parsePluginBridgeMessage({ sourceMatches: true, pluginId, data: rpc({ method: '' }), seen })).toBeNull();
    expect(parsePluginBridgeMessage({ sourceMatches: true, pluginId, data: rpc({ requestId: '' }), seen })).toBeNull();
    expect(parsePluginBridgeMessage({ sourceMatches: true, pluginId, data: rpc({ host_id: 'bad\nhost' }), seen })).toBeNull();
    const huge = rpc({ payload: { blob: 'x'.repeat(70 * 1024) } });
    expect(parsePluginBridgeMessage({ sourceMatches: true, pluginId, data: huge, seen })).toBeNull();
    const cyclic: Record<string, unknown> = rpc();
    cyclic.self = cyclic;
    expect(parsePluginBridgeMessage({ sourceMatches: true, pluginId, data: cyclic, seen })).toBeNull();
  });

  it('rejects replayed request ids', () => {
    const seen = new Set<string>();
    expect(parsePluginBridgeMessage({ sourceMatches: true, pluginId, data: rpc(), seen })).not.toBeNull();
    expect(parsePluginBridgeMessage({ sourceMatches: true, pluginId, data: rpc(), seen })).toBeNull();
  });
});

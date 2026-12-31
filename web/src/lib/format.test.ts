import { describe, expect, it } from 'vitest';
import { formatBytes, formatDuration, hasPermission } from './format';

describe('format helpers', () => {
  it('formats bytes', () => {
    expect(formatBytes(0)).toBe('0 B');
    expect(formatBytes(1024)).toBe('1.0 KiB');
    expect(formatBytes(10 * 1024 * 1024)).toBe('10 MiB');
  });
  it('formats durations', () => {
    expect(formatDuration(59)).toBe('0m 59s');
    expect(formatDuration(3661)).toBe('1h 1m');
    expect(formatDuration(90061)).toBe('1d 1h 1m');
  });
  it('checks permissions', () => {
    expect(hasPermission(['*'], 'sites:manage')).toBe(true);
    expect(hasPermission(['sites:read'], 'sites:manage')).toBe(false);
  });
});

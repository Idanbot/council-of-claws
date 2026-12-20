import { afterEach, expect, it, vi } from 'vitest';
import { get } from 'svelte/store';
import { initRealtime, logEntries, wsConnected } from '$lib/stores';

const sockets: Socket[] = [];
class Socket {
    onmessage?: (event: {data: string}) => void;
    onopen?: () => void;
    onclose?: () => void;
    constructor() { sockets.push(this); }
    close() { this.onclose?.(); }
    send(event: object) { this.onmessage?.({ data: JSON.stringify(event) }); }
}

afterEach(() => {
    vi.unstubAllGlobals();
    vi.useRealTimers();
    sockets.length = 0;
});

it('shares one stream, coalesces a burst, backs off and stops reconnecting after teardown', async () => {
    vi.useFakeTimers();
    vi.stubGlobal('WebSocket', Socket);
    const fetch = vi.fn(async () => Response.json({ recent_events: [] }));
    vi.stubGlobal('fetch', fetch);
    const stop = initRealtime()!;
    const stopSecond = initRealtime()!;
    expect(sockets).toHaveLength(1);
    sockets[0].onopen?.();
    expect(get(wsConnected)).toBe(true);
    sockets[0].send({event_type: 'log', agent_id: 'director', message: 'hello', level:'info', timestamp:'2026-01-01'});
    expect(get(logEntries).at(-1)?.message).toBe('hello');
    for (let i = 0; i < 50; i++) sockets[0].send({ event_type: 'audit', summary: 'task', timestamp: i });
    sockets[0].send({ event_type: 'openclaw_snapshot_updated' });
    sockets[0].send({ event_type: 'priority_nudge' });
    await vi.advanceTimersByTimeAsync(500);
    expect(fetch).toHaveBeenCalledTimes(1);
    stopSecond();
    sockets[0].close();
    await vi.advanceTimersByTimeAsync(1000);
    expect(sockets).toHaveLength(2);
    sockets[1].close();
    await vi.advanceTimersByTimeAsync(1000);
    expect(sockets).toHaveLength(2);
    stop();
    await vi.advanceTimersByTimeAsync(60000);
    expect(sockets).toHaveLength(2);
    expect(get(wsConnected)).toBe(false);
});

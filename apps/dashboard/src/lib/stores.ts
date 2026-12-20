import { writable, derived } from 'svelte/store';
import type { Agent, ConfiguredAgent, DashboardEvent, Overview } from './models';
import { getOverview } from './api';

export const systemState = writable<Overview | null>(null);
export const streamEvents = writable<DashboardEvent[]>([]);
export const wsConnected = writable(false);
export const apiHealthy = writable(false);
export const refreshing = writable(false);
export const lastRefreshed = writable<Date>(new Date());

function configuredToAgent(agent: ConfiguredAgent): Agent {
    return {
        agent_id: agent.agent_id,
        state: 'idle',
        current_task_id: null,
        priority: agent.priority,
        model: agent.primary_model,
        last_heartbeat_ts: 0,
        elapsed_seconds: 0
    };
}

// Derived stores for easier access
export const agents = derived(systemState, ($state) => {
    const liveAgents = $state?.active_agents || [];
    if (liveAgents.length > 0) return liveAgents;
    return ($state?.configured_agents || []).map(configuredToAgent);
});
export const activeTasks = derived(systemState, ($state) => {
    return [
        ...($state?.failed_tasks || []),
        ...($state?.blocked_tasks || [])
    ];
});

export const systemHealth = derived(systemState, ($state) => $state?.system_health);
export const liveAgents = derived(systemState, ($state) => $state?.active_agents || []);
export const transportStatus = derived(
    [wsConnected, apiHealthy],
    ([$wsConnected, $apiHealthy]) => {
        if ($wsConnected) return 'LIVE';
        if ($apiHealthy) return 'POLLING';
        return 'OFFLINE';
    }
);
export const infrastructureOnline = derived(
    [wsConnected, apiHealthy],
    ([$wsConnected, $apiHealthy]) => $wsConnected || $apiHealthy
);

let currentRefresh: Promise<void> | undefined;

export function refreshData(): Promise<void> {
    if (currentRefresh) return currentRefresh;
    refreshing.set(true);
    currentRefresh = getOverview().then(({data}) => {
        apiHealthy.set(Boolean(data));
        if (data) {
            systemState.set(data);
            streamEvents.set(data.recent_events || []);
            lastRefreshed.set(new Date());
        }
    }).finally(() => {
        currentRefresh = undefined;
        refreshing.set(false);
    });
    return currentRefresh;
}

interface LogEntry {
    agent_id: string;
    level: string;
    message: string;
    target?: string;
    timestamp: string;
}
export const logEntries = writable<LogEntry[]>([]);
let subscribers = 0;
let disconnect: (() => void) | undefined;

export function initRealtime() {
    if (typeof window === 'undefined') return;
    if (!disconnect) disconnect = startStream();
    subscribers++;
    let active = true;
    return () => {
        if (!active) return;
        active = false;
        if (--subscribers === 0) {
            disconnect?.();
            disconnect = undefined;
        }
    };
}

function startStream() {
    let socket: WebSocket;
    let stopped = false;
    let retry = 1000;
    let reconnectTimer: ReturnType<typeof setTimeout>;
    let refreshTimer: ReturnType<typeof setTimeout> | undefined;

    function scheduleRefresh() {
        clearTimeout(refreshTimer);
        refreshTimer = setTimeout(async () => {
            // A request started before this burst may have missed the last event.
            await currentRefresh;
            if (!stopped) await refreshData();
        }, 250);
    }

    function receive(event: MessageEvent) {
        let msg;
        try {
            msg = JSON.parse(event.data);
        } catch {
            return;
        }
        switch (msg?.event_type) {
            case 'log':
                logEntries.update(entries => [...entries, msg].slice(-500));
                break;
            case 'audit':
                streamEvents.update(entries => [msg, ...entries].slice(0, 100));
                scheduleRefresh();
                break;
            case 'priority_nudge':
            case 'openclaw_snapshot_updated':
            case 'heartbeat':
            case 'usage_updated':
                scheduleRefresh();
                break;
        }
    }

    function connect() {
        const protocol = location.protocol === 'https:' ? 'wss:' : 'ws:';
        socket = new WebSocket(`${protocol}//${location.host}/ws`);
        socket.onopen = () => {
            wsConnected.set(true);
            if (retry > 1000) scheduleRefresh();
            retry = 1000;
        };
        socket.onmessage = receive;
        socket.onclose = () => {
            wsConnected.set(false);
            if (stopped) return;
            reconnectTimer = setTimeout(connect, retry);
            retry = Math.min(30000, retry * 2);
        };
    }

    connect();
    return () => {
        stopped = true;
        clearTimeout(reconnectTimer);
        clearTimeout(refreshTimer);
        socket.onopen = socket.onmessage = socket.onclose = null;
        socket.close();
        wsConnected.set(false);
    };
}

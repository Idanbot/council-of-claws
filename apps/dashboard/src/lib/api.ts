// API client for council-of-claws dashboard
// Makes HTTP calls to backend at /api/*

import type {
    AdminRuntimeStatus,
    Agent,
    AgentsStatusReport,
    AnalyticsSummary,
    AuditEvent,
    CouncilRun,
    DashboardEvent,
    DiagnosticsReport,
    ModelProviderStatus,
    Overview,
    SkillDefinition,
    SystemHealth,
    Task,
    UsageSummary
} from './models';

const API_BASE = '/api';

export interface ApiError {
    message: string;
    status?: number;
}

async function apiCall<T>(
    endpoint: string,
    options: RequestInit = {}
): Promise<{ data?: T; error?: ApiError }> {
    try {
        const url = `${API_BASE}${endpoint}`;
        const response = await fetch(url, {
            headers: {
                'Content-Type': 'application/json',
                ...options.headers,
            },
            ...options,
        });

        const body = await response.text();
        if (!response.ok) {
            let message = `HTTP ${response.status}: ${response.statusText}`;
            if (response.headers.get('content-type')?.includes('application/json') && body) {
                message = JSON.parse(body).message || message;
            }
            return {
                error: {
                    message,
                    status: response.status,
                },
            };
        }

        return body.trim() ? { data: JSON.parse(body) as T } : {};
    } catch (err) {
        return {
            error: {
                message: err instanceof Error ? err.message : 'Unknown error',
            },
        };
    }
}

// Health endpoints
export async function getHealth() {
    return apiCall<{ service: string; status: string; timestamp?: string }>('/health');
}

export async function getHealthServices() {
    return apiCall<{ services: Array<{ name: string; status: string }>; timestamp: string }>('/health/services');
}

// Overview endpoints
export async function getOverview() {
    return apiCall<Overview>('/overview');
}

export async function getOverviewSystem() {
    return apiCall<SystemHealth>('/overview/system');
}

// Agent endpoints
export async function getAgents() {
    return apiCall<Agent[]>('/agents');
}

export async function getAgent(agentId: string) {
    return apiCall<{ agent?: Agent; runs?: unknown[]; usage?: unknown[] }>(`/agents/${agentId}`);
}

export async function getAgentsStatus() {
    return apiCall<AgentsStatusReport>('/agents/status');
}

// Task endpoints
export async function getTasks() {
    return apiCall<Task[]>('/tasks');
}

export async function getTask(taskId: string) {
    return apiCall<{ task: Task; runs?: unknown[] }>(`/tasks/${taskId}`);
}

// Council endpoints
export async function getCouncils() {
    return apiCall<CouncilRun[]>('/council');
}

export async function getCouncil(councilId: string) {
    return apiCall<CouncilRun>(`/council/${councilId}`);
}

// Usage endpoints
export async function getUsageSummary() {
    return apiCall<UsageSummary>('/usage');
}

export async function getUsageAgents() {
    return apiCall<UsageSummary['by_agent']>('/usage/agents');
}

export async function getUsageModels() {
    return apiCall<UsageSummary['by_model']>('/usage/models');
}

// Events endpoints
export async function getEvents() {
    return apiCall<DashboardEvent[]>('/events');
}

export async function getAudit() {
    return apiCall<AuditEvent[]>('/audit');
}

export async function getDiagnosticsReport() {
    return apiCall<DiagnosticsReport>('/diagnostics/report');
}

export async function getModelsStatus() {
    return apiCall<ModelProviderStatus>('/models/status');
}

export async function getAdminRuntimeStatus() {
    return apiCall<AdminRuntimeStatus>('/admin/runtime-status');
}

export async function getAnalyticsSummary() {
    return apiCall<AnalyticsSummary>('/analytics/summary');
}

export async function getSkills() {
    return apiCall<SkillDefinition[]>('/skills');
}

export async function getAdminConfig() {
    return apiCall<{ content: string }>('/admin/config');
}

export async function updateAdminConfig(content: string) {
    return apiCall<void>('/admin/config', {
        method: 'POST',
        body: JSON.stringify({ content }),
        headers: {
            'Content-Type': 'application/json'
        }
    });
}

export async function reloadAdminConfig() {
    return apiCall<void>('/admin/config/reload', { method: 'POST' });
}

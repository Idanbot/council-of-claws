import { afterEach, expect, it, vi } from 'vitest';
import { reloadAdminConfig, updateAdminConfig } from '$lib/api';

afterEach(() => vi.unstubAllGlobals());

it('accepts empty config save and reload responses and reports validation errors', async () => {
    vi.stubGlobal('fetch', vi.fn()
        .mockResolvedValueOnce(new Response(''))
        .mockResolvedValueOnce(new Response(null, { status: 204 }))
        .mockResolvedValueOnce(Response.json({message: 'Invalid JSON5'}, {status: 400})));
    expect((await updateAdminConfig('{}')).error).toBeUndefined();
    expect((await reloadAdminConfig()).error).toBeUndefined();
    expect((await updateAdminConfig('{')).error?.message).toContain('Invalid JSON5');
});

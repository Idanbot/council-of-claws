import { createServer, request, type Server } from 'node:http';
import { once } from 'node:events';
import { afterEach, expect, it } from 'vitest';
import { dashboardProxy } from '../../proxy';

const servers: Server[] = [];
const auth = 'Basic ' + Buffer.from('operator:test-password').toString('base64');

async function listen(server: Server) {
    servers.push(server);
    server.listen(0, '127.0.0.1');
    await once(server, 'listening');
    const address = server.address();
    if (!address || typeof address === 'string') throw new Error('Missing test address');
    return 'http://127.0.0.1:' + address.port;
}

afterEach(() => {
    for (const server of servers.splice(0)) {
        server.closeAllConnections();
        server.close();
    }
});

async function fixture() {
    const upstream = createServer((req, res) => {
        res.end(JSON.stringify({ path: req.url, auth: req.headers.authorization, cookie: req.headers.cookie }));
    });
    const url = await listen(upstream);
    const {middleware, upgrade} = dashboardProxy({
        OPERATOR_TOKEN: 'test-password',
        INTERNAL_API_BASE_URL: url,
        INTERNAL_GATEWAY_URL: url,
        PUBLIC_GATEWAY_URL: 'https://control.example/#token=secret'
    });
    const server = createServer((req, res) => middleware(req, res, () => res.end('ok')));
    server.on('upgrade', upgrade);
    return {upstream, url, base: await listen(server)};
}

it('gates control routes, strips gateway credentials and preserves queries', async () => {
    const {base} = await fixture();
    for (const path of ['/', '/admin', '/api/admin/config', '/gateway', '/gateway-api/info', '/orchestrator/info']) {
        const res = await fetch(base + path, {redirect: 'manual'});
        expect(res.status).toBe(401);
    }
    const headers = {Authorization: auth, Cookie: 'private=value'};
    const redirect = await fetch(base + '/gateway', {headers, redirect: 'manual'});
    expect(redirect.headers.get('location')).toBe('https://control.example/');
    const gateway = await fetch(base + '/gateway-api/info?mode=short', {headers});
    expect(await gateway.json()).toEqual({ path: '/info?mode=short' });
    const config = await fetch(base + '/api/admin/config', {headers});
    expect(await config.json()).toEqual({path: '/api/admin/config', auth: 'Bearer test-password'});
    const csrf = await fetch(base + '/api/admin/config/reload', {
        method: 'POST', headers: {...headers, Origin: 'https://other.example'}
    });
    expect(csrf.status).toBe(403);
});

it('only forwards authenticated same-origin upgrades and rewrites the host', async () => {
    const {base, upstream, url} = await fixture();
    const home = await fetch(base, {headers: {Authorization: auth, Accept: 'text/html'}});
    const cookie = home.headers.get('set-cookie')!.split(';')[0];
    const handshake = (origin: string, session = '') => new Promise<number>((resolve, reject) => {
        const req = request(base + '/ws?mode=logs', {
            headers: {origin, cookie: session, connection: 'Upgrade', upgrade: 'websocket'}
        });
        req.on('error', reject);
        req.on('response', res => { res.resume(); resolve(res.statusCode!); });
        req.on('upgrade', (res, socket) => { socket.destroy(); resolve(res.statusCode!); });
        req.end();
    });
    expect(await handshake(base)).toBe(401);
    expect(await handshake('https://other.example', cookie)).toBe(401);
    const received = once(upstream, 'upgrade');
    const connected = handshake(base, cookie);
    const [req, socket] = await received;
    socket.end('HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n');
    expect(await connected).toBe(101);
    expect(req.url).toBe('/ws?mode=logs');
    expect(req.headers.host).toBe(new URL(url).host);
    expect(req.headers.authorization).toBe('Bearer test-password');
    expect(req.headers.cookie).toBeUndefined();
});

it('reports an unavailable backend and keeps serving requests', async () => {
    const {base, upstream} = await fixture();
    upstream.close();
    await once(upstream, 'close');
    expect((await fetch(base + '/api/overview', {headers:{Authorization: auth}})).status).toBe(502);
    expect((await fetch(base + '/health')).status).toBe(200);
});

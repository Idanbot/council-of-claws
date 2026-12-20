import { createHash, randomBytes, timingSafeEqual } from 'node:crypto';
import type { IncomingMessage, ServerResponse } from 'node:http';
import type { Socket } from 'node:net';
import type { Duplex } from 'node:stream';
import { createProxyServer } from 'httpxy';

const digest = (value: string) => createHash('sha256').update(value).digest();

function sameOrigin(req: IncomingMessage) {
    if (req.headers['sec-fetch-site'] === 'cross-site') return false;
    const origin = req.headers.origin;
    if (!origin) return true;
    return origin === 'https://' + req.headers.host || origin === 'http://' + req.headers.host;
}

function failed(res: ServerResponse) {
    if (res.destroyed || res.writableEnded) return;
    if (res.headersSent) return res.destroy();
    res.writeHead(502, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify({ message: 'Upstream unavailable' }));
}

export function dashboardProxy(env: NodeJS.ProcessEnv) {
    const backend = new URL(env.INTERNAL_API_BASE_URL || 'http://127.0.0.1:8080');
    const gateway = new URL(env.INTERNAL_GATEWAY_URL || 'http://gateway:18789');
    const gatewayUI = new URL(env.PUBLIC_GATEWAY_URL || `http://127.0.0.1:${env.GATEWAY_PORT || 18789}/`);
    if (!['http:', 'https:'].includes(gatewayUI.protocol) || gatewayUI.username || gatewayUI.password) {
        throw new Error('Invalid PUBLIC_GATEWAY_URL');
    }
    gatewayUI.hash = '';
    gatewayUI.searchParams.delete('token');
    const token = env.OPERATOR_TOKEN?.trim();
    const expected = digest('Basic ' + Buffer.from(`operator:${token}`).toString('base64'));
    const enabled = Boolean(token && !token.startsWith('change-me'));
    const authenticated = (req: IncomingMessage) =>
        enabled && timingSafeEqual(expected, digest(req.headers.authorization || ''));

    // Browsers cannot set Authorization explicitly on a WebSocket handshake.
    // Issue a socket-only session cookie after successful HTTP authentication.
    const session = 'coc_ws=' + randomBytes(32).toString('base64url');
    const proxy = createProxyServer({ changeOrigin: true, proxyTimeout: 15000, upgradeTimeout: 5000 });

    function middleware(req: IncomingMessage, res: ServerResponse, next: () => void) {
        const path = req.url?.split('?')[0] ?? '';
        if (path === '/health') return next();
        res.setHeader('Cache-Control', 'private, no-store');
        if (!authenticated(req)) {
            res.writeHead(401, { 'WWW-Authenticate': 'Basic realm="Council operator"' });
            return res.end('Operator login required');
        }
        if (req.method !== 'GET' && req.method !== 'HEAD' && !sameOrigin(req)) {
            res.writeHead(403);
            return res.end();
        }
        delete req.headers.authorization;
        if (path === '/gateway') {
            res.writeHead(303, { Location: gatewayUI.href, 'Referrer-Policy': 'no-referrer' });
            return res.end();
        }
        const gatewayRequest = path.startsWith('/gateway-api/') || path.startsWith('/orchestrator/');
        if (gatewayRequest || path.startsWith('/api/')) {
            delete req.headers.cookie;
            if (gatewayRequest) {
                req.url = req.url!.replace(/^\/(gateway-api|orchestrator)\//, '/');
            } else if (path.startsWith('/api/admin/')) {
                req.headers.authorization = `Bearer ${token}`;
            }
            void proxy.web(req, res, { target: gatewayRequest ? gateway : backend }).catch(() => failed(res));
            return;
        }
        if (req.method === 'GET' && req.headers.accept?.includes('text/html')) {
            const secure = req.headers['x-forwarded-proto'] === 'https' ? '; Secure' : '';
            res.setHeader('Set-Cookie', `${session}; Path=/ws; HttpOnly; SameSite=Strict${secure}`);
        }
        next();
    }

    function upgrade(req: IncomingMessage, socket: Duplex, head: Buffer) {
        if (req.url?.split('?')[0] !== '/ws') return false;
        const validCookie = req.headers.cookie?.split(/;\s*/).some(c => timingSafeEqual(digest(c), digest(session)));
        if (!enabled || !sameOrigin(req) || (!authenticated(req) && !validCookie)) {
            socket.end('HTTP/1.1 401 Unauthorized\r\nConnection: close\r\n\r\n');
            return true;
        }
        delete req.headers.cookie;
        req.headers.authorization = `Bearer ${token}`;
        void proxy.ws(req, socket as Socket, {target: backend}, head).catch(() => socket.destroy());
        return true;
    }

    return { middleware, upgrade };
}

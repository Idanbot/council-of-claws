import { createServer } from 'node:http';
import { handler } from './build/handler.js';
import { dashboardProxy } from './proxy.ts';

const { middleware, upgrade } = dashboardProxy(process.env);
const server = createServer((req, res) => middleware(req, res, () => handler(req, res)));
server.on('upgrade', (req, socket, head) => {
    if (!upgrade(req, socket, head)) socket.destroy();
});
server.listen(Number(process.env.DASHBOARD_PORT || 3000), process.env.HOST || '0.0.0.0');

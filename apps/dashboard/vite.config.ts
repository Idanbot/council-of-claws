import { sveltekit } from '@sveltejs/kit/vite';
import tailwindcss from '@tailwindcss/vite';
import { defineConfig, loadEnv, type PreviewServer, type ViteDevServer } from 'vite';
import { dashboardProxy } from './proxy';

export default defineConfig(({mode}) => {
    function configure(server: ViteDevServer | PreviewServer) {
        const env = loadEnv(mode, '../..', ['OPERATOR_TOKEN', 'INTERNAL_', 'PUBLIC_GATEWAY_URL', 'GATEWAY_PORT']);
        const { middleware, upgrade } = dashboardProxy(env);
        server.middlewares.use(middleware);
        server.httpServer?.on('upgrade', upgrade);
    }
    return {
        plugins: [
            { name: 'dashboard-proxy', configureServer: configure, configurePreviewServer: configure },
            tailwindcss(),
            sveltekit()
        ]
    };
});

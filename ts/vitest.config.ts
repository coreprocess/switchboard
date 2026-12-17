// One Vitest setup for the whole workspace: logic is tested in Node, the browser tests in e2e/ run the real app.

import { defineConfig } from 'vitest/config';

export default defineConfig({
    test: {
        environment: 'node',
        include: ['**/*.test.ts'],
        exclude: ['**/node_modules/**', '**/dist/**', 'e2e/**'],
    },
});

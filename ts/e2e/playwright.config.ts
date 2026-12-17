// Runs against a server for development (`SIGN_IN=open`), through the dev server or the server's own copy of the app.

import process from 'node:process';
import { defineConfig, devices } from '@playwright/test';

export default defineConfig({
    testDir: 'tests',
    // the dev server prepares each page when it is opened for the first time
    timeout: 60_000,
    forbidOnly: Boolean(process.env.CI),
    use: {
        ...devices['Desktop Chrome'],
        baseURL: process.env.WEB_URL ?? 'http://127.0.0.1:5173',
        trace: 'retain-on-failure',
    },
});

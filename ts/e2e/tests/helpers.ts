import process from 'node:process';
import { expect, type Page } from '@playwright/test';

export const button = (page: Page, name: string) => page.getByRole('button', { name, exact: true });
export const field = (page: Page, name: string) => page.getByRole('textbox', { name, exact: true });

export const uniqueName = () => `e2e-${crypto.randomUUID()}`;

/** Sends a request past the page, like someone else. */
export async function send(page: Page, method: 'GET' | 'POST' | 'PUT' | 'DELETE', path: string, data?: object) {
    const response = await page.request.fetch(`/v1${path}`, { method, data });
    expect(response.ok(), `${method} ${path}: ${response.status()}`).toBe(true);
    return response.status() === 204 ? undefined : response.json();
}

export async function firstSpace(page: Page) {
    const { data } = await send(page, 'GET', '/spaces');
    return data[0];
}

/** Makes something in the first workspace. */
export async function create(page: Page, path: string, data: object) {
    const { id } = await firstSpace(page);
    return send(page, 'POST', path, { ...data, space_id: id });
}

/** What agents of the tests use: `MODEL`, a cheap one where the server reaches its models, or else any. */
export async function modelId(page: Page): Promise<string> {
    const { data } = await send(page, 'GET', '/models');
    return process.env.MODEL ?? data[0].id;
}

/** A profession with an environment of its own. */
export async function createProfession(page: Page) {
    const name = uniqueName();
    const environment = await create(page, '/environments', { name, networking: { type: 'unrestricted' } });
    const model = { id: await modelId(page) };
    const profession = await create(page, '/professions', { name, model, environment_id: environment.id });
    const remove = async () => {
        await send(page, 'DELETE', `/professions/${profession.id}`);
        await send(page, 'DELETE', `/environments/${environment.id}`);
    };
    return { profession, environment, remove };
}

/** Starts an agent past the page. */
export async function startAgent(page: Page, professionId: string, name: string, text: string) {
    const source = { type: 'profession', profession_id: professionId };
    return create(page, '/crews', { name, source, message: { text } });
}

/** Another workspace, for tests that go from one to the other. */
export async function createSpace(page: Page) {
    const space = await send(page, 'POST', '/spaces', { name: uniqueName(), mcp_servers: [] });
    return { space, remove: () => send(page, 'DELETE', `/spaces/${space.id}`) };
}

export const spaceChoice = (page: Page) => page.getByRole('combobox', { name: 'Workspace', exact: true });

export async function chooseSpace(page: Page, name: string) {
    await spaceChoice(page).click();
    await page.getByRole('option', { name, exact: true }).click();
}

/** Answers the question whether something is to be deleted, ended or removed. */
export async function confirm(page: Page, name: string) {
    await page.getByRole('alertdialog').getByRole('button', { name, exact: true }).click();
}

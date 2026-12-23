// From one workspace to the other, wherever someone is.

import { expect, type Page, test } from '@playwright/test';
import {
    button,
    chooseSpace,
    createProfession,
    createSpace,
    field,
    firstSpace,
    send,
    spaceChoice,
    uniqueName,
} from './helpers.ts';

const question = (page: Page) => page.getByRole('alertdialog', { name: 'Leave this page?' });
const emptyList = (page: Page) => page.getByText('There are no professions in this workspace yet.');

test('the page of one thing leads to the list of the other workspace', async ({ page }) => {
    const { profession, remove } = await createProfession(page);
    const { space, remove: removeSpace } = await createSpace(page);
    const first = await firstSpace(page);
    await page.goto(`/professions/${profession.id}`);
    await expect(spaceChoice(page)).toHaveText(first.name);

    await chooseSpace(page, space.name);
    await expect(page).toHaveURL(/\/professions$/);
    await expect(emptyList(page)).toBeVisible();
    await expect(spaceChoice(page)).toHaveText(space.name);
    await page.reload();
    await expect(spaceChoice(page)).toHaveText(space.name);

    // a page brings its workspace with it
    await page.goBack();
    await expect(page.getByRole('heading', { level: 1, name: profession.name })).toBeVisible();
    await expect(spaceChoice(page)).toHaveText(first.name);

    // what a list was narrowed down to belongs to the workspace that is left
    await page.goto(`/agents?profession=${profession.id}&all=yes`);
    await expect(page.getByRole('combobox', { name: 'Profession' })).toHaveValue(profession.id);
    await chooseSpace(page, space.name);
    await expect(page).toHaveURL(/\/agents$/);
    await expect(spaceChoice(page)).toHaveText(space.name);

    await removeSpace();
    await remove();
});

test('whoever stays because of unsaved changes stays in the workspace', async ({ page }) => {
    const { profession, remove } = await createProfession(page);
    const { space, remove: removeSpace } = await createSpace(page);
    const first = await firstSpace(page);
    await page.goto(`/professions/${profession.id}`);
    await field(page, 'Description').fill('Not saved');

    await chooseSpace(page, space.name);
    await question(page).getByRole('button', { name: 'Stay' }).click();
    await expect(field(page, 'Description')).toHaveValue('Not saved');
    await expect(spaceChoice(page)).toHaveText(first.name);
    await button(page, 'Save').click();
    await expect(page.getByText('Saved version 2').first()).toBeVisible();

    await field(page, 'Description').fill('Not saved either');
    await chooseSpace(page, space.name);
    await question(page).getByRole('button', { name: 'Leave' }).click();
    await expect(emptyList(page)).toBeVisible();
    await expect(spaceChoice(page)).toHaveText(space.name);
    expect(await send(page, 'GET', `/professions/${profession.id}`)).toMatchObject({ description: 'Not saved' });

    await removeSpace();
    await remove();
});

test('something new that is not saved stays in its workspace, too', async ({ page }) => {
    const { space, remove } = await createSpace(page);
    const first = await firstSpace(page);
    const name = uniqueName();
    await page.goto('/environments/new');
    await field(page, 'Name').fill(name);
    await chooseSpace(page, space.name);
    await question(page).getByRole('button', { name: 'Stay' }).click();
    await expect(spaceChoice(page)).toHaveText(first.name);
    await expect(field(page, 'Name')).toHaveValue(name);
    await button(page, 'Create').click();
    await expect(page).toHaveURL(/\/environments\/env_/);
    const path = new URL(page.url()).pathname;
    expect(await send(page, 'GET', path)).toMatchObject({ name, space_id: first.id });
    await send(page, 'DELETE', path);
    await remove();
});

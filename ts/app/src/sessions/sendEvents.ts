import { answer } from '@this/switchboard-api/client.ts';
import type { IncomingEvent } from '@this/switchboard-api/types.ts';
import { api } from '../api.ts';

/** Sends events to a session: all of them are recorded, or none. */
export function sendEvents(id: string, ...events: IncomingEvent[]) {
    return answer(api.POST('/v1/sessions/{id}/events', { params: { path: { id } }, body: { events } }));
}

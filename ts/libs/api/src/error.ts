import type { components } from './schema.gen.ts';
import type { ErrorKind } from './types.ts';

type ErrorBody = components['schemas']['ErrorBody'];

/** A request the server refused or could not carry out; the message is meant for the person who sent it. */
export class ApiError extends Error {
    readonly status: number;
    readonly kind: ErrorKind | undefined;

    constructor(status: number, message: string, kind?: ErrorKind) {
        super(message);
        this.name = 'ApiError';
        this.status = status;
        this.kind = kind;
    }

    /** Asking again cannot help: the request itself is the problem. */
    get isFinal(): boolean {
        return this.status >= 400 && this.status < 500 && this.status !== 408 && this.status !== 429;
    }
}

/** A request that got no answer. */
export class UnreachableError extends Error {
    constructor(cause: unknown) {
        super('The server cannot be reached.', { cause });
        this.name = 'UnreachableError';
    }
}

/** No request can be sent before the person signs in again. */
export class SignInEndedError extends Error {
    constructor() {
        super('Your sign-in has ended.');
        this.name = 'SignInEndedError';
    }
}

/** Whether the person has to sign in again: the browser has no sign-in left, or the server refuses it. */
export function isSignInEnded(error: unknown): boolean {
    return error instanceof SignInEndedError || (error instanceof ApiError && error.status === 401);
}

/** Whether what was asked for does not exist, or not for the person who asks. */
export function isNotFound(error: unknown): boolean {
    return error instanceof ApiError && error.status === 404;
}

/** Whether asking again cannot help. Everything else, like a lost network in any form, may pass. */
export function isFinalError(error: unknown): boolean {
    return error instanceof SignInEndedError || (error instanceof ApiError && error.isFinal);
}

function isErrorBody(body: unknown): body is ErrorBody {
    return (
        typeof body === 'object' &&
        body !== null &&
        'error' in body &&
        typeof body.error === 'object' &&
        body.error !== null &&
        'message' in body.error &&
        typeof body.error.message === 'string'
    );
}

/** What a failed answer says; a proxy in between may answer with something else than the API's errors. */
export function toApiError(status: number, body: unknown): ApiError {
    if (isErrorBody(body)) {
        return new ApiError(status, body.error.message, body.error.type);
    }
    if (status === 413) {
        return new ApiError(status, 'This is larger than the server accepts.');
    }
    return new ApiError(status, `The server answered with status ${status}.`);
}

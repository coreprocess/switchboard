/** The address if it leads to the web. Addresses written by others can also be scripts, or name programs to start. */
export function webAddress(address: unknown): string | undefined {
    if (typeof address !== 'string' || !URL.canParse(address)) {
        return undefined;
    }
    const { protocol, href } = new URL(address);
    return protocol === 'https:' || protocol === 'http:' ? href : undefined;
}

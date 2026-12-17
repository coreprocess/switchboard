// The server's rule for host names (`is_host_pattern`), so that a mistake shows while it is made.

const LABEL = /^(?!-)[a-z0-9-]{1,63}(?<!-)$/i;

/** Whether the text names a host or, with `*.` in front, every host below a domain. */
export function isHostPattern(pattern: string): boolean {
    const host = pattern.replace(/^\*\./, '');
    const labels = host.split('.');
    return host.length <= 253 && labels.length > 1 && labels.every((label) => LABEL.test(label));
}

export function hostProblem(hosts: string[]): string | undefined {
    const bad = hosts.find((host) => host.trim() !== '' && !isHostPattern(host.trim()));
    return bad === undefined
        ? undefined
        : `“${bad.trim()}” is not a host name (example.com, or *.example.com for every name below it).`;
}

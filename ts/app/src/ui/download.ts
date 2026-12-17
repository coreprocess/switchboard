/** Lets the browser save something as a file. */
export function download(name: string, content: Blob) {
    const url = URL.createObjectURL(content);
    const link = document.createElement('a');
    link.href = url;
    link.download = name;
    link.click();
    URL.revokeObjectURL(url);
}

export function downloadText(name: string, text: string, type = 'text/plain') {
    download(name, new Blob([text], { type }));
}

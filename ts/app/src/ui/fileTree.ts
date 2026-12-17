export type TreeNode = { name: string; path: string; children?: TreeNode[] };

/** Sorts paths with `/` into folders: folders first, both by name. */
export function buildTree(paths: string[]): TreeNode[] {
    const root: TreeNode[] = [];
    for (const path of paths) {
        const parts = path.split('/');
        let level = root;
        parts.forEach((name, index) => {
            const isFile = index === parts.length - 1;
            if (isFile) {
                level.push({ name, path });
                return;
            }
            let folder = level.find((node) => node.name === name && node.children !== undefined);
            if (folder === undefined) {
                folder = { name, path: parts.slice(0, index + 1).join('/'), children: [] };
                level.push(folder);
            }
            level = folder.children ?? [];
        });
    }
    return sorted(root);
}

function sorted(nodes: TreeNode[]): TreeNode[] {
    const rank = ({ children }: TreeNode) => (children === undefined ? 1 : 0);
    return nodes
        .map((node) => (node.children === undefined ? node : { ...node, children: sorted(node.children) }))
        .sort((one, other) => rank(one) - rank(other) || one.name.localeCompare(other.name, 'en'));
}

import { makeStyles, mergeClasses, Tree, TreeItem, TreeItemLayout, tokens } from '@fluentui/react-components';
import { DocumentRegular, FolderRegular } from '@fluentui/react-icons';
import { useMemo } from 'react';
import { buildTree, type TreeNode } from './fileTree.ts';

const useStyles = makeStyles({
    selected: { backgroundColor: tokens.colorNeutralBackground1Selected, fontWeight: tokens.fontWeightSemibold },
    layout: { overflowWrap: 'anywhere' },
});

type Props = { label: string; paths: string[]; selected: string | undefined; onSelect: (path: string) => void };

/** Files in their folders; a click shows one. */
export function FileTree({ label, paths, selected, onSelect }: Props) {
    const tree = useMemo(() => buildTree(paths), [paths]);
    const folders = useMemo(() => paths.flatMap(foldersOf), [paths]);
    return (
        <Tree aria-label={label} defaultOpenItems={folders}>
            {tree.map((node) => (
                <Node key={node.path} node={node} selected={selected} onSelect={onSelect} />
            ))}
        </Tree>
    );
}

function foldersOf(path: string): string[] {
    const parts = path.split('/').slice(0, -1);
    return parts.map((_, index) => `${parts.slice(0, index + 1).join('/')}/`);
}

function Node({ node, selected, onSelect }: { node: TreeNode } & Pick<Props, 'selected' | 'onSelect'>) {
    const styles = useStyles();
    if (node.children !== undefined) {
        return (
            <TreeItem itemType="branch" value={`${node.path}/`}>
                <TreeItemLayout className={styles.layout} iconBefore={<FolderRegular />}>
                    {node.name}
                </TreeItemLayout>
                <Tree>
                    {node.children.map((child) => (
                        <Node key={child.path} node={child} selected={selected} onSelect={onSelect} />
                    ))}
                </Tree>
            </TreeItem>
        );
    }
    const isSelected = node.path === selected;
    return (
        <TreeItem
            itemType="leaf"
            value={node.path}
            aria-current={isSelected ? 'true' : undefined}
            // also what Enter and Space do
            onClick={() => onSelect(node.path)}
        >
            <TreeItemLayout
                className={mergeClasses(styles.layout, isSelected && styles.selected)}
                iconBefore={<DocumentRegular />}
            >
                {node.name}
            </TreeItemLayout>
        </TreeItem>
    );
}

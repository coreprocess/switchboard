import { Badge, Button } from '@fluentui/react-components';
import { ArrowUndoRegular } from '@fluentui/react-icons';
import { useIsEditing } from '../ui/Editing.ts';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';

type Props = { what: string; differs: boolean; onReset: () => void };

/** Keeps “MCP” as it is. */
const lowerFirst = (text: string) => text.charAt(0).toLowerCase() + text.slice(1);

/** Marks what an agent has other than what it inherits, and takes that back. */
export function Differs({ what, differs, onReset }: Props) {
    const { rowCentered } = useLayoutStyles();
    const isEditing = useIsEditing();
    if (!differs) {
        return null;
    }
    return (
        <span className={rowCentered}>
            <Badge appearance="tint" color="brand">
                Differs: {lowerFirst(what)}
            </Badge>
            {isEditing && (
                <Button size="small" appearance="subtle" icon={<ArrowUndoRegular />} onClick={onReset}>
                    Reset {lowerFirst(what)}
                </Button>
            )}
        </span>
    );
}

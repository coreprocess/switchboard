import { makeStyles, tokens } from '@fluentui/react-components';
import { CopyButton } from './CopyButton.tsx';

const useStyles = makeStyles({
    root: { display: 'inline-flex', alignItems: 'center', maxWidth: '100%', minWidth: 0, verticalAlign: 'middle' },
    id: {
        fontFamily: tokens.fontFamilyMonospace,
        fontSize: tokens.fontSizeBase200,
        color: tokens.colorNeutralForeground2,
        overflow: 'hidden',
        textOverflow: 'ellipsis',
        whiteSpace: 'nowrap',
    },
});

export function CopyableId({ id }: { id: string }) {
    const styles = useStyles();
    return (
        <span className={styles.root}>
            <code className={styles.id} title={id}>
                {id}
            </code>
            <CopyButton text={id} label="Copy the ID" />
        </span>
    );
}

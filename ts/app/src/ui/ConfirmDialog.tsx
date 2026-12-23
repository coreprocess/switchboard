import {
    Button,
    Dialog,
    DialogActions,
    DialogBody,
    DialogContent,
    DialogSurface,
    DialogTitle,
    makeStyles,
} from '@fluentui/react-components';
import type { ReactNode } from 'react';
import { ErrorMessage } from './ErrorMessage.tsx';

const useStyles = makeStyles({ consequence: { padding: '12px 0' } });

type Props = {
    /** The question, naming the thing: “Delete the skill “reports”?” */
    question: string;
    consequence: ReactNode;
    /** What the button that goes on says. */
    label: string;
    /** Whether the consequence is known; nothing can be confirmed before. */
    isReady?: boolean;
    isPending?: boolean;
    error?: unknown;
    onConfirm: () => void;
    onClose: () => void;
};

/** Asks before something that others feel or that cannot be taken back. */
export function ConfirmDialog(props: Props) {
    const { question, consequence, label, isReady = true, isPending, error, onConfirm, onClose } = props;
    const styles = useStyles();
    return (
        <Dialog modalType="alert" open onOpenChange={onClose}>
            <DialogSurface>
                <DialogBody>
                    <DialogTitle>{question}</DialogTitle>
                    <DialogContent>
                        <div className={styles.consequence}>{consequence}</div>
                        <ErrorMessage error={error} />
                    </DialogContent>
                    <DialogActions>
                        <Button onClick={onClose}>Cancel</Button>
                        <Button appearance="primary" disabled={!isReady || isPending} onClick={onConfirm}>
                            {label}
                        </Button>
                    </DialogActions>
                </DialogBody>
            </DialogSurface>
        </Dialog>
    );
}

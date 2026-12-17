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
import { useMutation } from '@tanstack/react-query';
import type { ReactNode } from 'react';
import { ErrorMessage } from './ErrorMessage.tsx';

const useStyles = makeStyles({
    content: { display: 'flex', flexDirection: 'column', gap: '16px', padding: '8px 0 16px' },
});

type Props<T> = {
    title: string;
    submitLabel: string;
    submit: () => Promise<T>;
    onDone?: (result: T) => void;
    onClose: () => void;
    children: ReactNode;
};

/** A small form in a dialog. It stays open, with the error, when the server refuses. */
export function FormDialog<T>({ title, submitLabel, submit, onDone, onClose, children }: Props<T>) {
    const styles = useStyles();
    const run = useMutation({
        mutationFn: submit,
        onSuccess: (result) => {
            onClose();
            onDone?.(result);
        },
    });
    return (
        <Dialog modalType="alert" open onOpenChange={onClose}>
            <DialogSurface>
                <form
                    onSubmit={(event) => {
                        event.preventDefault();
                        run.mutate();
                    }}
                >
                    <DialogBody>
                        <DialogTitle>{title}</DialogTitle>
                        <DialogContent className={styles.content}>
                            {children}
                            <ErrorMessage error={run.error} />
                        </DialogContent>
                        <DialogActions>
                            <Button onClick={onClose}>Cancel</Button>
                            <Button appearance="primary" type="submit" disabled={run.isPending}>
                                {submitLabel}
                            </Button>
                        </DialogActions>
                    </DialogBody>
                </form>
            </DialogSurface>
        </Dialog>
    );
}

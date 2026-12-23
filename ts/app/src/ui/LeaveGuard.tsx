import {
    Button,
    Dialog,
    DialogActions,
    DialogBody,
    DialogContent,
    DialogSurface,
    DialogTitle,
} from '@fluentui/react-components';
import { useEffect } from 'react';
import { type Location, type NavigateOptions, useBlocker } from 'react-router';

const address = ({ pathname, search }: Location) => pathname + search;

/** For leaving a page because its work is done: it was saved, sent or deleted, and nothing is lost. */
export const AFTER_DONE = { state: { isDone: true } } satisfies NavigateOptions;

/** The state stays in the browser's history, where going back or forward finds it: that is nobody's work being done. */
const isAfterDone = ({ state }: Location, action: string) => action !== 'POP' && state?.isDone === true;

/** Asks before a page is left with something that was entered and neither saved nor sent. */
export function LeaveGuard({ isDirty }: { isDirty: boolean }) {
    const blocker = useBlocker(
        ({ currentLocation, nextLocation, historyAction }) =>
            isDirty && address(currentLocation) !== address(nextLocation) && !isAfterDone(nextLocation, historyAction)
    );

    useEffect(() => {
        if (!isDirty) {
            return undefined;
        }
        const warn = (event: BeforeUnloadEvent) => event.preventDefault();
        window.addEventListener('beforeunload', warn);
        return () => window.removeEventListener('beforeunload', warn);
    }, [isDirty]);

    return (
        <Dialog modalType="alert" open={blocker.state === 'blocked'} onOpenChange={() => blocker.reset?.()}>
            <DialogSurface>
                <DialogBody>
                    <DialogTitle>Leave this page?</DialogTitle>
                    <DialogContent>What you entered here is not saved and would be lost.</DialogContent>
                    <DialogActions>
                        <Button onClick={() => blocker.reset?.()}>Stay</Button>
                        <Button appearance="primary" onClick={() => blocker.proceed?.()}>
                            Leave
                        </Button>
                    </DialogActions>
                </DialogBody>
            </DialogSurface>
        </Dialog>
    );
}

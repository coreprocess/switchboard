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
import { type Location, useBlocker } from 'react-router';

const address = ({ pathname, search }: Location) => pathname + search;

/** Asks before a page with unsaved changes is left. */
export function LeaveGuard({ isDirty }: { isDirty: boolean }) {
    const blocker = useBlocker(
        ({ currentLocation, nextLocation }) => isDirty && address(currentLocation) !== address(nextLocation)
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
                    <DialogTitle>Leave without saving?</DialogTitle>
                    <DialogContent>Your changes on this page are not saved and would be lost.</DialogContent>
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

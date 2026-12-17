import { Toast, Toaster, ToastTitle, useId, useToastController } from '@fluentui/react-components';
import { createContext, type ReactNode, useCallback, useContext } from 'react';

type Notify = (text: string) => void;

const NotifyContext = createContext<Notify>(() => undefined);

/** Says shortly that something worked. Errors stay where they happened instead. */
export function useNotify(): Notify {
    return useContext(NotifyContext);
}

export function Notifications({ children }: { children: ReactNode }) {
    const toasterId = useId('toaster');
    const { dispatchToast } = useToastController(toasterId);
    const notify = useCallback(
        (text: string) => {
            dispatchToast(
                <Toast>
                    <ToastTitle>{text}</ToastTitle>
                </Toast>,
                { intent: 'success' }
            );
        },
        [dispatchToast]
    );
    return (
        <NotifyContext value={notify}>
            {children}
            <Toaster toasterId={toasterId} position="bottom-end" />
        </NotifyContext>
    );
}

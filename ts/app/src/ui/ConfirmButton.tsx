import {
    Button,
    type ButtonProps,
    Dialog,
    DialogActions,
    DialogBody,
    DialogContent,
    DialogSurface,
    DialogTitle,
    DialogTrigger,
} from '@fluentui/react-components';
import { useMutation } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';
import { ErrorMessage } from './ErrorMessage.tsx';

type Props = {
    label: string;
    icon?: ButtonProps['icon'];
    /** The question, naming the thing: "Archive the agent 'ops'?" */
    question: string;
    consequence: ReactNode;
    action: () => Promise<unknown>;
    /** Runs once the action is done and the dialog is closed. */
    onDone?: () => void;
    appearance?: ButtonProps['appearance'];
    size?: ButtonProps['size'];
    disabled?: boolean;
    /** Shows the icon alone. */
    isIconOnly?: boolean;
};

/** A button for what cannot be taken back: it asks first. */
export function ConfirmButton(props: Props) {
    const { label, icon, question, consequence, action, onDone, appearance, size, disabled, isIconOnly } = props;
    const [isOpen, setIsOpen] = useState(false);
    const run = useMutation({
        mutationFn: action,
        onSuccess: () => {
            setIsOpen(false);
            onDone?.();
        },
    });
    const open = () => {
        run.reset();
        setIsOpen(true);
    };
    return (
        <Dialog modalType="alert" open={isOpen} onOpenChange={(_, data) => setIsOpen(data.open)}>
            <Button
                icon={icon}
                appearance={appearance}
                size={size}
                disabled={disabled}
                onClick={open}
                aria-label={isIconOnly ? label : undefined}
                title={isIconOnly ? label : undefined}
            >
                {isIconOnly ? undefined : label}
            </Button>
            <DialogSurface>
                <DialogBody>
                    <DialogTitle>{question}</DialogTitle>
                    <DialogContent>
                        <p>{consequence}</p>
                        <ErrorMessage error={run.error} />
                    </DialogContent>
                    <DialogActions>
                        <DialogTrigger disableButtonEnhancement>
                            <Button>Cancel</Button>
                        </DialogTrigger>
                        <Button appearance="primary" disabled={run.isPending} onClick={() => run.mutate()}>
                            {label}
                        </Button>
                    </DialogActions>
                </DialogBody>
            </DialogSurface>
        </Dialog>
    );
}

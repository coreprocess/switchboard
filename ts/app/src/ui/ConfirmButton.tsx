import { Button, type ButtonProps } from '@fluentui/react-components';
import { type QueryClient, useMutation, useQuery } from '@tanstack/react-query';
import { type ReactNode, useId, useState } from 'react';
import { useNavigate } from 'react-router';
import { ConfirmDialog } from './ConfirmDialog.tsx';
import { AFTER_DONE } from './LeaveGuard.tsx';
import { Loaded } from './Loaded.tsx';

/** What a person has to know before they confirm; a function loads it when the question is asked. */
type Consequence = ReactNode | ((queries: QueryClient) => Promise<ReactNode>);

type Props = {
    label: string;
    icon?: ButtonProps['icon'];
    question: string;
    consequence: Consequence;
    action: () => Promise<unknown>;
    /** Where to go after something with a page of its own was deleted. */
    leaveTo?: string;
    /** Runs once the action is done and the dialog is closed. */
    onDone?: () => void;
    appearance?: ButtonProps['appearance'];
    size?: ButtonProps['size'];
    /** Shows the icon alone. */
    isIconOnly?: boolean;
};

type LoadedDialogProps = Omit<Parameters<typeof ConfirmDialog>[0], 'consequence' | 'isReady'> & {
    load: (queries: QueryClient) => Promise<ReactNode>;
};

/** The question can be answered as soon as its consequence is known, not before. */
function LoadedConfirmDialog({ load, ...props }: LoadedDialogProps) {
    const consequence = useQuery({
        queryKey: ['consequence', useId()],
        queryFn: ({ client }) => load(client),
        // asked once for every time the dialog opens, and never answered by an earlier answer
        staleTime: 'static',
        gcTime: 0,
        structuralSharing: false,
    });
    return (
        <ConfirmDialog
            {...props}
            isReady={consequence.isSuccess}
            consequence={<Loaded query={consequence}>{(known) => known}</Loaded>}
        />
    );
}

/** A button for what cannot be taken back: it asks first. */
export function ConfirmButton(props: Props) {
    const { label, icon, question, consequence, action, leaveTo, onDone, appearance, size, isIconOnly } = props;
    const navigate = useNavigate();
    const [isOpen, setIsOpen] = useState(false);
    const run = useMutation({
        mutationFn: async () => {
            await action();
            if (leaveTo !== undefined) {
                // the page has to be gone before everything is read again: it would show that its thing does not exist
                await navigate(leaveTo, { ...AFTER_DONE, flushSync: true });
            }
        },
        onSuccess: () => {
            setIsOpen(false);
            onDone?.();
        },
    });
    const open = () => {
        run.reset();
        setIsOpen(true);
    };
    const dialog = {
        question,
        label,
        isPending: run.isPending,
        error: run.error,
        onConfirm: () => run.mutate(),
        onClose: () => setIsOpen(false),
    };
    return (
        <>
            <Button
                icon={icon}
                appearance={appearance}
                size={size}
                onClick={open}
                aria-label={isIconOnly ? label : undefined}
                title={isIconOnly ? label : undefined}
            >
                {isIconOnly ? undefined : label}
            </Button>
            {isOpen &&
                (typeof consequence === 'function' ? (
                    <LoadedConfirmDialog {...dialog} load={consequence} />
                ) : (
                    <ConfirmDialog {...dialog} consequence={consequence} />
                ))}
        </>
    );
}

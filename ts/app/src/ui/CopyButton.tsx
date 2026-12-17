import { Button, Tooltip } from '@fluentui/react-components';
import { CheckmarkRegular, CopyRegular } from '@fluentui/react-icons';
import { useState } from 'react';

const CONFIRMED_MS = 1500;

export function CopyButton({ text, label }: { text: string; label: string }) {
    const [isCopied, setIsCopied] = useState(false);
    const copy = async () => {
        await navigator.clipboard.writeText(text);
        setIsCopied(true);
        setTimeout(() => setIsCopied(false), CONFIRMED_MS);
    };
    return (
        <Tooltip content={isCopied ? 'Copied' : label} relationship="label">
            <Button
                size="small"
                appearance="subtle"
                icon={isCopied ? <CheckmarkRegular /> : <CopyRegular />}
                onClick={copy}
            />
        </Tooltip>
    );
}

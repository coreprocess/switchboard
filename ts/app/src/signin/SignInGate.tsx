import { Button, makeStyles, Spinner } from '@fluentui/react-components';
import { answer } from '@this/switchboard-api/client.ts';
import { type ReactNode, useEffect, useState } from 'react';
import { api, setTokenSource } from '../api.ts';
import { ErrorMessage } from '../ui/ErrorMessage.tsx';
import { SignInContext } from './SignInContext.ts';
import { startSignIn } from './signIn.ts';

const useStyles = makeStyles({
    page: { height: '100%', display: 'grid', placeContent: 'center', justifyItems: 'center', gap: '16px' },
});

/** Finds out who is in front of the screen before anything else is loaded. */
async function identify() {
    const signIn = await startSignIn(await answer(api.GET('/v1/sign_in_config')));
    if (signIn === undefined) {
        return undefined;
    }
    setTokenSource(signIn.accessToken);
    return { signIn, identity: await answer(api.GET('/v1/me')) };
}

// once per page, not per mount: the answer in the address can be redeemed only once
const identified = identify();

type State = { person?: Awaited<typeof identified>; error?: unknown };

export function SignInGate({ children }: { children: ReactNode }) {
    const styles = useStyles();
    const [state, setState] = useState<State>({});

    useEffect(() => {
        identified.then(
            (person) => setState({ person }),
            (error: unknown) => setState({ error })
        );
    }, []);

    if (state.person !== undefined) {
        return <SignInContext value={state.person}>{children}</SignInContext>;
    }
    return (
        <main className={styles.page}>
            {state.error === undefined ? (
                <Spinner label="Signing in" />
            ) : (
                <>
                    <ErrorMessage error={state.error} title="You could not be signed in" />
                    <Button onClick={() => window.location.assign('/')}>Try again</Button>
                </>
            )}
        </main>
    );
}

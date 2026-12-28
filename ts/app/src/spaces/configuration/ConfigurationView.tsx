import {
    Button,
    Dialog,
    DialogActions,
    DialogBody,
    DialogContent,
    DialogSurface,
    DialogTitle,
    MessageBar,
    MessageBarBody,
    makeStyles,
    tokens,
} from '@fluentui/react-components';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { McpConfiguration } from '@this/switchboard-api/types.ts';
import { useId, useLayoutEffect, useRef, useState } from 'react';
import { api } from '../../api.ts';
import { mcpConfigurationsQuery } from '../../queries.ts';
import { useIsDark } from '../../theme.ts';
import { Loaded } from '../../ui/Loaded.tsx';
import { useLayoutStyles } from '../../ui/useLayoutStyles.ts';
import { createViewHost, type ViewHost } from './viewHost.ts';

/** The document every frame begins with. The server serves it with a policy of its own and names it in the app's. */
const LOADER = '/mcp-view-loader.html';
const MIN_HEIGHT = 240;

const useStyles = makeStyles({
    surface: { maxWidth: 'min(1000px, calc(100vw - 48px))', width: '100%' },
    content: { display: 'flex', flexDirection: 'column', gap: '12px' },
    // the line around the page is the border of an element of its own: a border of the frame would come on top of
    // its width and make the dialog scroll sideways
    border: {
        border: `1px solid ${tokens.colorNeutralStroke2}`,
        borderRadius: tokens.borderRadiusMedium,
        overflow: 'hidden',
        backgroundColor: tokens.colorNeutralBackground1,
    },
    // never taller than what the dialog shows: a page that centres something in its frame would put it out of sight
    frame: {
        display: 'block',
        width: '100%',
        minHeight: `${MIN_HEIGHT}px`,
        maxHeight: 'calc(100dvh - 260px)',
        border: 'none',
    },
});

/** A server and the environment whose credential reaches it. */
export type ServerChoice = { server: string; environment_id?: string };

type PageProps = {
    spaceId: string;
    choice: ServerChoice;
    html: string;
    toolInput: unknown;
    toolResult: unknown;
    /** The revision of what was stored when the page was fetched. */
    revision: number | undefined;
    /** What the page's last save came to: what was kept, or nothing when a later save was not kept. */
    onSaved: (saved: McpConfiguration | undefined) => void;
    hostRef: { current: ViewHost | undefined };
};

/**
 * The page of the server in a frame that can reach nothing: an origin of its own without a name, no network. The
 * frame begins with the loader, which takes the page once. Messages count only when they come from the frame's window;
 * an origin without a name cannot be addressed, so answers go to whatever is in the frame, which is the loader or the
 * page it became.
 */
function PageFrame({ spaceId, choice, html, toolInput, toolResult, revision, onSaved, hostRef }: PageProps) {
    const styles = useStyles();
    const queries = useQueryClient();
    const isDark = useIsDark();
    const frame = useRef<HTMLIFrameElement>(null);
    const basedOn = useRef(revision);
    // The tool that checks a configuration is known by what its call did: something was kept.
    const checkingTool = useRef<string>(undefined);
    const [height, setHeight] = useState(MIN_HEIGHT);
    const [hasLeft, setHasLeft] = useState(false);
    const [isSilent, setIsSilent] = useState(false);
    // What the frame was opened with stays, whatever the pages around it show by now: one host speaks with one frame
    // from its loader to its end, and a frame is never handed a second page.
    const opened = useRef({ spaceId, choice, html, toolInput, toolResult, isDark });
    const saved = useRef(onSaved);
    saved.current = onSaved;

    useLayoutEffect(() => {
        const { spaceId, choice, html, toolInput, toolResult, isDark } = opened.current;
        const host = createViewHost({
            html,
            toolInput,
            toolResult,
            theme: isDark ? 'dark' : 'light',
            locale: navigator.language,
            post: (message) => frame.current?.contentWindow?.postMessage(message, '*'),
            callTool: async (name, input, signal) => {
                const body = { ...choice, name, arguments: input, based_on: basedOn.current };
                const params = { path: { id: spaceId } };
                const call = api.POST('/v1/spaces/{id}/mcp_configurations/call', { params, body, signal });
                // a save that kept nothing, because the server refused it or the call failed, ends what the dialog
                // says of the save before it; calls of the page's other tools say nothing about a save
                const keptNothing = () => {
                    if (name === checkingTool.current) {
                        saved.current(undefined);
                    }
                };
                const called = await answer(call).catch((error: unknown) => {
                    keptNothing();
                    throw error;
                });
                if (called.saved) {
                    checkingTool.current = name;
                    basedOn.current = called.saved.revision;
                    saved.current(called.saved);
                    // the page hears of its save at once; what the app shows around it follows by itself
                    queries.invalidateQueries();
                } else {
                    keptNothing();
                }
                return called.result;
            },
            onHeight: setHeight,
            onLeft: () => setHasLeft(true),
            onSilent: () => setIsSilent(true),
        });
        hostRef.current = host;
        const listen = (event: MessageEvent<unknown>) => {
            if (frame.current !== null && event.source === frame.current.contentWindow) {
                host.receive(event.data);
            }
        };
        window.addEventListener('message', listen);
        return () => {
            window.removeEventListener('message', listen);
            // whatever the page still has running is given up with its frame
            host.close();
            hostRef.current = undefined;
        };
    }, [queries, hostRef]);

    if (isSilent) {
        return (
            <MessageBar intent="error" role="alert">
                <MessageBarBody>
                    The configuration page could not be loaded into its frame. Switchboard has to be opened under the
                    address it is set up with (PUBLIC_URL).
                </MessageBarBody>
            </MessageBar>
        );
    }
    if (hasLeft) {
        return (
            <MessageBar intent="error" role="alert">
                <MessageBarBody>The page left its frame and was closed. Close this and open it again.</MessageBarBody>
            </MessageBar>
        );
    }
    return (
        <div className={styles.border}>
            <iframe
                ref={frame}
                className={styles.frame}
                style={{ height: `${Math.max(height, MIN_HEIGHT)}px` }}
                title="Configuration page of the MCP server"
                sandbox="allow-scripts"
                referrerPolicy="no-referrer"
                src={LOADER}
            />
        </div>
    );
}

type Props = { spaceId: string; choice: ServerChoice; onClose: () => void };

/** Shows the configuration page a server brings, and keeps what the server accepts when the person saves in it. */
export function ConfigurationView({ spaceId, choice, onClose }: Props) {
    const styles = useStyles();
    const { quiet } = useLayoutStyles();
    const host = useRef<ViewHost>(undefined);
    const isClosing = useRef(false);
    const queries = useQueryClient();
    const [saved, setSaved] = useState<McpConfiguration>();
    const page = useQuery({
        queryKey: ['mcp_configuration_page', useId()],
        // whoever closes before the page came stops waiting for it
        queryFn: ({ signal }) => {
            const params = { path: { id: spaceId } };
            return answer(api.POST('/v1/spaces/{id}/mcp_configurations/page', { params, body: choice, signal }));
        },
        // fetched once for every time the dialog opens: what is being edited is not replaced under the person
        staleTime: 'static',
        gcTime: 0,
        retry: false,
        structuralSharing: false,
    });
    const close = async () => {
        if (isClosing.current) {
            return;
        }
        isClosing.current = true;
        // the page gets a moment to finish, never more: its open calls are given up
        await host.current?.teardown();
        onClose();
        // somebody else may have saved meanwhile, which is what a refused save of this page says
        queries.invalidateQueries({ queryKey: mcpConfigurationsQuery(spaceId).queryKey });
    };
    return (
        <Dialog modalType="alert" open onOpenChange={close}>
            <DialogSurface className={styles.surface}>
                <DialogBody>
                    <DialogTitle>Configure {choice.server}</DialogTitle>
                    <DialogContent className={styles.content}>
                        <span className={quiet}>
                            This page comes from the MCP server. What you save in it is checked by the server and kept
                            by Switchboard for this workspace.
                        </span>
                        <Loaded query={page}>
                            {(loaded) => (
                                <PageFrame
                                    spaceId={spaceId}
                                    choice={choice}
                                    html={loaded.html}
                                    toolInput={loaded.arguments}
                                    toolResult={loaded.result}
                                    revision={loaded.revision ?? undefined}
                                    onSaved={setSaved}
                                    hostRef={host}
                                />
                            )}
                        </Loaded>
                        {saved !== undefined && (
                            <MessageBar intent="success">
                                <MessageBarBody>Saved: {saved.summary || 'a configuration'}</MessageBarBody>
                            </MessageBar>
                        )}
                    </DialogContent>
                    <DialogActions>
                        <Button appearance="primary" onClick={close}>
                            Close
                        </Button>
                    </DialogActions>
                </DialogBody>
            </DialogSurface>
        </Dialog>
    );
}

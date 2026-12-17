import {
    Badge,
    Button,
    makeStyles,
    mergeClasses,
    OverlayDrawer,
    Spinner,
    Subtitle2,
    Tooltip,
    tokens,
} from '@fluentui/react-components';
import {
    BotRegular,
    BoxRegular,
    BrainCircuitRegular,
    ChatMultipleRegular,
    DatabaseRegular,
    KeyMultipleRegular,
    LightbulbRegular,
    NavigationRegular,
    PlugConnectedRegular,
    RocketRegular,
    SignOutRegular,
} from '@fluentui/react-icons';
import { Suspense, useState } from 'react';
import { NavLink, Outlet, useLocation } from 'react-router';
import { usePerson } from '../signin/SignInContext.ts';

const NARROW = '@media (max-width: 900px)';

const useStyles = makeStyles({
    shell: {
        height: '100%',
        display: 'grid',
        gridTemplateColumns: '232px minmax(0, 1fr)',
        gridTemplateRows: 'auto minmax(0, 1fr)',
        backgroundColor: tokens.colorNeutralBackground2,
        [NARROW]: { gridTemplateColumns: 'minmax(0, 1fr)' },
    },
    notice: {
        gridColumn: '1 / -1',
        padding: '4px 16px',
        textAlign: 'center',
        fontSize: tokens.fontSizeBase200,
        color: tokens.colorNeutralForeground1,
        backgroundColor: tokens.colorPaletteYellowBackground2,
    },
    side: {
        gridColumn: 1,
        gridRow: 2,
        borderRight: `1px solid ${tokens.colorNeutralStroke2}`,
        backgroundColor: tokens.colorNeutralBackground3,
        [NARROW]: { display: 'none' },
    },
    content: {
        gridColumn: 2,
        gridRow: 2,
        display: 'flex',
        flexDirection: 'column',
        minHeight: 0,
        [NARROW]: { gridColumn: 1 },
    },
    topBar: {
        display: 'none',
        alignItems: 'center',
        gap: '8px',
        padding: '6px 12px',
        borderBottom: `1px solid ${tokens.colorNeutralStroke2}`,
        backgroundColor: tokens.colorNeutralBackground3,
        [NARROW]: { display: 'flex' },
    },
    main: { flex: 1, minHeight: 0, overflowY: 'auto', outlineStyle: 'none' },
    panel: { height: '100%', display: 'flex', flexDirection: 'column', padding: '16px 12px', boxSizing: 'border-box' },
    brand: { display: 'flex', alignItems: 'center', gap: '8px', padding: '0 8px 16px', margin: 0 },
    brandIcon: { color: tokens.colorBrandForeground1, fontSize: '22px' },
    links: { listStyleType: 'none', margin: 0, padding: 0, display: 'flex', flexDirection: 'column', gap: '2px' },
    link: {
        display: 'flex',
        alignItems: 'center',
        gap: '10px',
        padding: '8px 10px',
        borderRadius: tokens.borderRadiusMedium,
        color: tokens.colorNeutralForeground2,
        textDecorationLine: 'none',
        fontSize: tokens.fontSizeBase300,
        ':hover': { backgroundColor: tokens.colorNeutralBackground3Hover, color: tokens.colorNeutralForeground1 },
        ':focus-visible': { outline: `2px solid ${tokens.colorStrokeFocus2}` },
        '& svg': { fontSize: '20px', flexShrink: 0 },
    },
    active: {
        backgroundColor: tokens.colorNeutralBackground1,
        color: tokens.colorNeutralForeground1,
        fontWeight: tokens.fontWeightSemibold,
        '& svg': { color: tokens.colorBrandForeground1 },
    },
    person: {
        marginTop: 'auto',
        display: 'flex',
        alignItems: 'center',
        gap: '8px',
        padding: '12px 8px 0',
        borderTop: `1px solid ${tokens.colorNeutralStroke2}`,
    },
    name: { flex: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' },
    loading: { padding: '48px' },
});

const AREAS = [
    { to: '/sessions', label: 'Sessions', icon: <ChatMultipleRegular /> },
    { to: '/agents', label: 'Agents', icon: <BotRegular /> },
    { to: '/deployments', label: 'Deployments', icon: <RocketRegular /> },
    { to: '/environments', label: 'Environments', icon: <BoxRegular /> },
    { to: '/vaults', label: 'Vaults', icon: <KeyMultipleRegular /> },
    { to: '/memory', label: 'Memory', icon: <DatabaseRegular /> },
    { to: '/skills', label: 'Skills', icon: <LightbulbRegular /> },
    { to: '/models', label: 'Models', icon: <BrainCircuitRegular /> },
];

function SidePanel({ onNavigate }: { onNavigate?: () => void }) {
    const styles = useStyles();
    const { identity, signIn } = usePerson();
    return (
        <div className={styles.panel}>
            <div className={styles.brand}>
                <PlugConnectedRegular className={styles.brandIcon} />
                <Subtitle2>Switchboard</Subtitle2>
            </div>
            <nav aria-label="Areas">
                <ul className={styles.links}>
                    {AREAS.map((area) => (
                        <li key={area.to}>
                            <NavLink
                                to={area.to}
                                onClick={onNavigate}
                                className={({ isActive }) => mergeClasses(styles.link, isActive && styles.active)}
                            >
                                {area.icon}
                                {area.label}
                            </NavLink>
                        </li>
                    ))}
                </ul>
            </nav>
            <div className={styles.person}>
                <span className={styles.name} title={identity.name}>
                    {identity.name}
                </span>
                <Badge appearance="tint" color={identity.role === 'admin' ? 'brand' : 'informative'}>
                    {identity.role === 'admin' ? 'Admin' : 'User'}
                </Badge>
                {!signIn.isOpen && (
                    <Tooltip content="Sign out" relationship="label">
                        <Button
                            size="small"
                            appearance="subtle"
                            icon={<SignOutRegular />}
                            onClick={() => signIn.signOut()}
                        />
                    </Tooltip>
                )}
            </div>
        </div>
    );
}

export function Shell() {
    const styles = useStyles();
    const { signIn } = usePerson();
    const { pathname } = useLocation();
    const [isMenuOpen, setIsMenuOpen] = useState(false);
    return (
        <div className={styles.shell}>
            {signIn.isOpen && (
                <div className={styles.notice}>
                    Development server: nobody signs in, and everyone who reaches it is an admin.
                </div>
            )}
            <div className={styles.side}>
                <SidePanel />
            </div>
            <div className={styles.content}>
                <div className={styles.topBar}>
                    <Button
                        appearance="subtle"
                        icon={<NavigationRegular />}
                        aria-label="Open the menu"
                        onClick={() => setIsMenuOpen(true)}
                    />
                    <Subtitle2>Switchboard</Subtitle2>
                </div>
                <OverlayDrawer open={isMenuOpen} onOpenChange={(_, data) => setIsMenuOpen(data.open)} size="small">
                    <SidePanel onNavigate={() => setIsMenuOpen(false)} />
                </OverlayDrawer>
                {/* a new element for every page, so that each one begins at its top */}
                <main key={pathname} className={styles.main}>
                    <Suspense fallback={<Spinner className={styles.loading} />}>
                        <Outlet />
                    </Suspense>
                </main>
            </div>
        </div>
    );
}

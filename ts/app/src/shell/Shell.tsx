import {
    Badge,
    Button,
    Dropdown,
    makeStyles,
    mergeClasses,
    Option,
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
    BuildingMultipleRegular,
    DatabaseRegular,
    LightbulbRegular,
    NavigationRegular,
    NumberSymbolRegular,
    PersonStarRegular,
    PlugConnectedRegular,
    SignOutRegular,
} from '@fluentui/react-icons';
import { useQuery } from '@tanstack/react-query';
import { type ReactElement, Suspense, useState } from 'react';
import { NavLink, Outlet, useLocation, useNavigate } from 'react-router';
import { spacesQuery } from '../queries.ts';
import { usePerson } from '../signin/SignInContext.ts';
import { withSpace } from '../spaces/chosenSpace.ts';
import { type Right, useSpaces } from '../spaces/SpaceContext.ts';
import { SpaceProvider } from '../spaces/SpaceProvider.tsx';
import { Loaded } from '../ui/Loaded.tsx';
import { AppearanceChoice } from './AppearanceChoice.tsx';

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
    space: { display: 'flex', flexDirection: 'column', gap: '4px', padding: '0 8px 12px' },
    spaceLabel: { fontSize: tokens.fontSizeBase200, color: tokens.colorNeutralForeground3 },
    spaceChoice: { minWidth: 0 },
    spaceName: { fontWeight: tokens.fontWeightSemibold, overflow: 'hidden', textOverflow: 'ellipsis' },
    brandIcon: { color: tokens.colorBrandForeground1, fontSize: '22px' },
    appearance: { marginLeft: 'auto' },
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

type Area = { to: string; label: string; icon: ReactElement };
/** An area of a workspace, for who has one of the rights in it; without `needs`, for every member. */
type SpaceArea = Area & { needs?: Right[] };

const SPACE_AREAS: SpaceArea[] = [
    { to: '/agents', label: 'Agents', icon: <BotRegular /> },
    { to: '/professions', label: 'Professions', icon: <PersonStarRegular /> },
    { to: '/environments', label: 'Environments', icon: <BoxRegular />, needs: ['configure'] },
    { to: '/skills', label: 'Skills', icon: <LightbulbRegular />, needs: ['configure'] },
    { to: '/memory', label: 'Memory', icon: <DatabaseRegular />, needs: ['read_all', 'configure'] },
];
const MODELS: Area = { to: '/models', label: 'Models', icon: <BrainCircuitRegular /> };
const FOR_ADMINS: Area[] = [
    { to: '/channels', label: 'Channels', icon: <NumberSymbolRegular /> },
    { to: '/workspaces', label: 'Workspaces', icon: <BuildingMultipleRegular /> },
];

/** The areas the person has a use for. */
function useAreas(): Area[] {
    const { identity } = usePerson();
    const { current } = useSpaces();
    const ofSpace = SPACE_AREAS.filter(
        ({ needs }) => current !== undefined && (needs?.some((right) => current.rights[right]) ?? true)
    );
    const isAdmin = identity.role === 'admin';
    // the models matter to whoever chooses them for others
    const canConfigure = current?.rights.configure === true;
    return [...ofSpace, ...(isAdmin || canConfigure ? [MODELS] : []), ...(isAdmin ? FOR_ADMINS : [])];
}

/** Says which workspace the pages show, and lets people with several choose. */
function SpaceChoice({ onNavigate }: { onNavigate?: () => void }) {
    const styles = useStyles();
    const navigate = useNavigate();
    const { pathname } = useLocation();
    const { spaces, current, select } = useSpaces();
    if (current === undefined) {
        return null;
    }
    const choose = (id: string) => {
        const area = SPACE_AREAS.find(({ to }) => pathname === to || pathname.startsWith(`${to}/`));
        if (area === undefined) {
            select(id);
        } else {
            // a page of one thing, and what a list was narrowed down to, belong to the workspace that is left
            navigate(area.to, { state: withSpace(id), replace: pathname === area.to });
        }
        onNavigate?.();
    };
    return (
        <div className={styles.space}>
            <span className={styles.spaceLabel} id="space-choice">
                Workspace
            </span>
            {spaces.length === 1 ? (
                <span className={styles.spaceName} title={current.name}>
                    {current.name}
                </span>
            ) : (
                <Dropdown
                    className={styles.spaceChoice}
                    aria-labelledby="space-choice"
                    value={current.name}
                    selectedOptions={[current.id]}
                    onOptionSelect={(_, data) => data.optionValue !== undefined && choose(data.optionValue)}
                >
                    {spaces.map(({ id, name }) => (
                        <Option key={id} value={id}>
                            {name}
                        </Option>
                    ))}
                </Dropdown>
            )}
        </div>
    );
}

function SidePanel({ onNavigate }: { onNavigate?: () => void }) {
    const styles = useStyles();
    const { identity, signIn } = usePerson();
    const areas = useAreas();
    return (
        <div className={styles.panel}>
            <div className={styles.brand}>
                <PlugConnectedRegular className={styles.brandIcon} />
                <Subtitle2>Switchboard</Subtitle2>
                <AppearanceChoice className={styles.appearance} />
            </div>
            <SpaceChoice onNavigate={onNavigate} />
            <nav aria-label="Areas">
                <ul className={styles.links}>
                    {areas.map((area) => (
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

/** Everything behind the sign-in: first of all the workspaces of the person. */
export function Shell() {
    const spaces = useQuery(spacesQuery);
    return (
        <Loaded query={spaces}>
            {(all) => (
                <SpaceProvider spaces={all}>
                    <Frame />
                </SpaceProvider>
            )}
        </Loaded>
    );
}

function Frame() {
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

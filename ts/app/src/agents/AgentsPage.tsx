import { Button, makeStyles, SearchBox, Select, Switch } from '@fluentui/react-components';
import { AddRegular } from '@fluentui/react-icons';
import { keepPreviousData, useInfiniteQuery, useQuery } from '@tanstack/react-query';
import { useDeferredValue } from 'react';
import { useNavigate, useSearchParams } from 'react-router';
import { crewsQuery, professionsQuery } from '../queries.ts';
import { useCan, useCanStart, useSpace } from '../spaces/SpaceContext.ts';
import { EmptyNote } from '../ui/EmptyNote.tsx';
import { Loaded } from '../ui/Loaded.tsx';
import { Page } from '../ui/Page.tsx';
import { TextLink } from '../ui/TextLink.tsx';
import { useLayoutStyles } from '../ui/useLayoutStyles.ts';
import { CrewCard } from './CrewCard.tsx';

const useStyles = makeStyles({ profession: { minWidth: '200px' }, more: { alignSelf: 'center' } });

/** The filters are part of the address, so that a list can be linked to and the way back leads to it. */
function useFilters() {
    const [params, setParams] = useSearchParams();
    const set = (name: string, value: string) =>
        setParams(
            (before) => {
                const next = new URLSearchParams(before);
                next.delete(name);
                if (value !== '') {
                    next.set(name, value);
                }
                return next;
            },
            { replace: true }
        );
    const all = new URLSearchParams(params);
    all.set('all', 'yes');
    return {
        /** The same list with those that are done. */
        allAddress: `?${all}`,
        showsAll: params.get('all') === 'yes',
        onlyMine: params.get('mine') === 'yes',
        profession: params.get('profession') ?? '',
        name: params.get('name') ?? '',
        set,
    };
}

type NothingProps = { isFiltered: boolean; showsAll: boolean; allAddress: string };

function Nothing({ isFiltered, showsAll, allAddress }: NothingProps) {
    if (showsAll) {
        return <EmptyNote>{isFiltered ? 'Nothing matches.' : 'There are no agents here.'}</EmptyNote>;
    }
    return (
        <EmptyNote>
            {isFiltered ? 'Nothing matches.' : 'Nobody works, waits for a decision, or has a loop or a channel.'} Agents
            that are done are left out: <TextLink to={allAddress}>show all</TextLink>
        </EmptyNote>
    );
}

export function AgentsPage() {
    const styles = useStyles();
    const { column, rowCentered } = useLayoutStyles();
    const navigate = useNavigate();
    const space = useSpace();
    const canStart = useCanStart();
    // everyone else sees none but their own anyway
    const canReadAll = useCan('read_all');
    const { allAddress, showsAll, onlyMine, profession, name, set } = useFilters();
    const professions = useQuery(professionsQuery(space.id)).data ?? [];
    const wanted = useDeferredValue(name.trim());
    const crews = useInfiniteQuery({
        ...crewsQuery({
            space_id: space.id,
            active: !showsAll,
            mine: onlyMine,
            profession_id: profession === '' ? undefined : profession,
            name: wanted === '' ? undefined : wanted,
        }),
        placeholderData: keepPreviousData,
    });
    const query = { ...crews, data: crews.data?.pages.flatMap(({ data }) => data) };
    return (
        <Page
            title="Agents"
            about="Each block is a crew: the lead, and below it the agents it started."
            actions={
                canStart && (
                    <Button appearance="primary" icon={<AddRegular />} onClick={() => navigate('/agents/new')}>
                        Start an agent
                    </Button>
                )
            }
        >
            <div className={rowCentered}>
                <SearchBox
                    placeholder="Search"
                    aria-label="Search in agents"
                    value={name}
                    onChange={(_, data) => set('name', data.value)}
                />
                <Select
                    className={styles.profession}
                    aria-label="Profession"
                    value={profession}
                    onChange={(event) => set('profession', event.target.value)}
                >
                    <option value="">All professions</option>
                    {professions.map(({ id, name }) => (
                        <option key={id} value={id}>
                            {name}
                        </option>
                    ))}
                </Select>
                {canReadAll && (
                    <Switch
                        label="Only mine"
                        checked={onlyMine}
                        onChange={(_, data) => set('mine', data.checked ? 'yes' : '')}
                    />
                )}
                <Switch
                    label="Show all"
                    checked={showsAll}
                    onChange={(_, data) => set('all', data.checked ? 'yes' : '')}
                />
            </div>
            <Loaded query={query}>
                {(views) => (
                    <div className={column}>
                        {views.length === 0 && (
                            <Nothing
                                isFiltered={wanted !== '' || profession !== '' || onlyMine}
                                showsAll={showsAll}
                                allAddress={allAddress}
                            />
                        )}
                        {views.map((view) => (
                            <CrewCard key={view.crew.id} view={view} />
                        ))}
                        {crews.hasNextPage && (
                            <Button
                                className={styles.more}
                                disabled={crews.isFetchingNextPage}
                                onClick={() => crews.fetchNextPage()}
                            >
                                Show older crews
                            </Button>
                        )}
                    </div>
                )}
            </Loaded>
        </Page>
    );
}

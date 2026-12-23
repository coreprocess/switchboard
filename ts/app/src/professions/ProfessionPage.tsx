import { Button } from '@fluentui/react-components';
import { DeleteRegular, HistoryRegular, PlayRegular } from '@fluentui/react-icons';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { answer } from '@this/switchboard-api/client.ts';
import type { Profession } from '@this/switchboard-api/types.ts';
import { useNavigate, useParams } from 'react-router';
import { affectedNote } from '../affected/AffectedNote.tsx';
import { useSaveWarning } from '../affected/useSaveWarning.ts';
import { api } from '../api.ts';
import { professionQuery } from '../queries.ts';
import { useCan, useSpace } from '../spaces/SpaceContext.ts';
import { OfSpace } from '../spaces/SpaceProvider.tsx';
import { ConfirmButton } from '../ui/ConfirmButton.tsx';
import { CopyableId } from '../ui/CopyableId.tsx';
import { DefinitionEditor } from '../ui/DefinitionEditor.tsx';
import { AFTER_DONE } from '../ui/LeaveGuard.tsx';
import { Loaded } from '../ui/Loaded.tsx';
import { Moment } from '../ui/Moment.tsx';
import { useNotify } from '../ui/notify.tsx';
import { Page } from '../ui/Page.tsx';
import { ProfessionFields } from './ProfessionFields.tsx';
import { NEW_PROFESSION, PROFESSION_NAMES, professionProblem, toForm, toSpec } from './professionForm.ts';
import { saveProfession } from './saveProfession.ts';

const parent = { label: 'Professions', to: '/professions' };

export function NewProfessionPage() {
    const navigate = useNavigate();
    const notify = useNotify();
    const space = useSpace();
    return (
        <Page title="New profession" parent={parent}>
            <DefinitionEditor
                current={NEW_PROFESSION}
                names={PROFESSION_NAMES}
                canEdit={useCan('configure')}
                problem={professionProblem}
                save={(form) => answer(api.POST('/v1/professions', { body: { ...toSpec(form), space_id: space.id } }))}
                revisionOf={(saved) => saved.version}
                onSaved={({ id, name }) => {
                    notify(`Created ${name}`);
                    navigate(`/professions/${id}`, AFTER_DONE);
                }}
            >
                {(form, change) => <ProfessionFields form={form} onChange={change} />}
            </DefinitionEditor>
        </Page>
    );
}

function ProfessionView({ profession }: { profession: Profession }) {
    const navigate = useNavigate();
    const notify = useNotify();
    const queries = useQueryClient();
    const warn = useSaveWarning('professions', profession.id);
    const { id, name, version, updated_by, updated_at } = profession;
    return (
        <Page
            title={name}
            parent={parent}
            about={
                <>
                    Version {version}, saved <Moment time={updated_at} />
                    {/* without a person, Switchboard took something out that was deleted */}
                    {updated_by ? ` by ${updated_by.name}` : ' because something it named was deleted'} ·{' '}
                    <CopyableId id={id} />
                </>
            }
            actions={
                <>
                    <Button
                        appearance="primary"
                        icon={<PlayRegular />}
                        onClick={() => navigate(`/agents/new?profession=${id}`)}
                    >
                        Start an agent
                    </Button>
                    <Button onClick={() => navigate(`/agents?profession=${id}&all=yes`)}>Agents</Button>
                    <Button icon={<HistoryRegular />} onClick={() => navigate(`/professions/${id}/versions`)}>
                        Versions
                    </Button>
                    <ConfirmButton
                        label="Delete"
                        icon={<DeleteRegular />}
                        question={`Delete the profession “${name}”?`}
                        consequence={(queries) =>
                            affectedNote(
                                queries,
                                'professions',
                                id,
                                'Agents that have it keep what they have now, without the profession; no agent can be started from it any more. Its versions are lost.'
                            )
                        }
                        action={() => answer(api.DELETE('/v1/professions/{id}', { params: { path: { id } } }))}
                        leaveTo={parent.to}
                    />
                </>
            }
        >
            <DefinitionEditor
                current={toForm(profession)}
                revision={version}
                names={PROFESSION_NAMES}
                canEdit
                problem={professionProblem}
                warn={warn}
                save={(form, basedOn = version) => saveProfession(id, basedOn, toSpec(form))}
                revisionOf={(saved) => saved.version}
                onSaved={(saved) => {
                    // until it is read again, the old state would look like someone else's change
                    queries.setQueryData(professionQuery(id).queryKey, saved);
                    notify(`Saved version ${saved.version}`);
                }}
            >
                {(form, change) => <ProfessionFields form={form} onChange={change} />}
            </DefinitionEditor>
        </Page>
    );
}

export function ProfessionPage() {
    const { id = '' } = useParams();
    return (
        <Loaded query={useQuery(professionQuery(id))} parent={parent}>
            {(profession) => (
                <OfSpace spaceId={profession.space_id}>
                    <ProfessionView key={profession.id} profession={profession} />
                </OfSpace>
            )}
        </Loaded>
    );
}

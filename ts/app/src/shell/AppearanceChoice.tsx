import { Button, Menu, MenuItemRadio, MenuList, MenuPopover, MenuTrigger, Tooltip } from '@fluentui/react-components';
import { DarkThemeRegular } from '@fluentui/react-icons';
import { type Appearance, readAppearance } from '../appearance.ts';
import { chooseAppearance, useAppearance } from '../theme.ts';

const NAME = 'appearance';
const LABELS: Record<Appearance, string> = { system: 'As the system', light: 'Light', dark: 'Dark' };

/** Lets a person choose light or dark against the system; the browser keeps the choice. */
export function AppearanceChoice({ className }: { className?: string }) {
    const appearance = useAppearance();
    return (
        <Menu
            checkedValues={{ [NAME]: [appearance] }}
            onCheckedValueChange={(_, { checkedItems }) => chooseAppearance(readAppearance(checkedItems[0]))}
        >
            <MenuTrigger disableButtonEnhancement>
                <Tooltip content="Appearance" relationship="label">
                    <Button className={className} size="small" appearance="subtle" icon={<DarkThemeRegular />} />
                </Tooltip>
            </MenuTrigger>
            <MenuPopover>
                <MenuList>
                    {Object.entries(LABELS).map(([value, label]) => (
                        <MenuItemRadio key={value} name={NAME} value={value}>
                            {label}
                        </MenuItemRadio>
                    ))}
                </MenuList>
            </MenuPopover>
        </Menu>
    );
}

import { makeStyles, tokens } from '@fluentui/react-components';
import { memo } from 'react';
import ReactMarkdown, { type Components } from 'react-markdown';
import remarkGfm from 'remark-gfm';

const border = `1px solid ${tokens.colorNeutralStroke2}`;

const useStyles = makeStyles({
    markdown: {
        lineHeight: tokens.lineHeightBase400,
        overflowWrap: 'anywhere',
        '& > :first-child': { marginTop: 0 },
        '& > :last-child': { marginBottom: 0 },
        '& p, & ul, & ol, & pre, & table, & blockquote': { margin: '0 0 12px' },
        '& ul, & ol': { paddingLeft: '24px' },
        '& li > p': { marginBottom: '4px' },
        '& h1, & h2, & h3, & h4, & h5, & h6': {
            margin: '20px 0 8px',
            fontSize: tokens.fontSizeBase400,
            lineHeight: tokens.lineHeightBase400,
            fontWeight: tokens.fontWeightSemibold,
        },
        '& h1': { fontSize: tokens.fontSizeBase500, lineHeight: tokens.lineHeightBase500 },
        '& a': { color: tokens.colorBrandForegroundLink },
        '& code': {
            fontFamily: tokens.fontFamilyMonospace,
            fontSize: '0.9em',
            padding: '1px 4px',
            borderRadius: tokens.borderRadiusSmall,
            backgroundColor: tokens.colorNeutralBackground3,
        },
        '& pre': {
            padding: '12px',
            overflowX: 'auto',
            borderRadius: tokens.borderRadiusMedium,
            backgroundColor: tokens.colorNeutralBackground3,
        },
        '& pre code': { padding: 0, backgroundColor: 'transparent', overflowWrap: 'normal' },
        '& blockquote': {
            paddingLeft: '12px',
            borderLeft: `3px solid ${tokens.colorNeutralStroke1}`,
            color: tokens.colorNeutralForeground2,
        },
        '& table': { display: 'block', overflowX: 'auto', borderCollapse: 'collapse' },
        '& th, & td': { padding: '4px 10px', border, textAlign: 'left', verticalAlign: 'top' },
        '& th': { backgroundColor: tokens.colorNeutralBackground3 },
        '& hr': { border: 'none', borderTop: border, margin: '16px 0' },
    },
});

const components: Components = {
    a: ({ href, children }) => (
        <a href={href} target="_blank" rel="noopener noreferrer">
            {children}
        </a>
    ),
    // loading a picture from an address an agent wrote could tell others what the agent knows
    img: ({ src, alt }) => (
        <a href={typeof src === 'string' ? src : undefined} target="_blank" rel="noopener noreferrer">
            {alt || 'Picture'}
        </a>
    ),
};

const plugins = [remarkGfm];

/** Markdown without a style of its own. HTML in it is shown as text, and nothing is loaded from elsewhere. */
export function BareMarkdown({ text }: { text: string }) {
    return (
        <ReactMarkdown remarkPlugins={plugins} components={components}>
            {text}
        </ReactMarkdown>
    );
}

/** Text an agent wrote. */
export const Markdown = memo(function Markdown({ text }: { text: string }) {
    const styles = useStyles();
    return (
        <div className={styles.markdown}>
            <BareMarkdown text={text} />
        </div>
    );
});

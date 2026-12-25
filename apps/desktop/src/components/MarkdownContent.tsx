import { Fragment } from 'react';
import { openWebPage } from '../api/tauriBridge';
import {
  parseMarkdownBlocks,
  type InlineSegment,
  type MarkdownBlock,
} from '../rules/markdownBlocks';

export interface MarkdownContentProps {
  readonly text: string;
  readonly onError?: (text: string) => void;
}

function InlineRuns({
  segments,
  onError,
}: {
  readonly segments: readonly InlineSegment[];
  readonly onError?: (text: string) => void;
}) {
  return (
    <>
      {segments.map((segment, idx) => {
        switch (segment.kind) {
          case 'text':
            return <Fragment key={idx}>{segment.text}</Fragment>;
          case 'code':
            return (
              <code key={idx} className="md-inline-code">
                {segment.text}
              </code>
            );
          case 'strong':
            return <strong key={idx}>{segment.text}</strong>;
          case 'link':
            return (
              <a
                key={idx}
                href={segment.href}
                className="md-link"
                title={segment.href}
                onClick={(event) => {
                  event.preventDefault();
                  void openWebPage(segment.href).then((opened) => {
                    if (!opened.ok) onError?.(opened.error);
                  });
                }}
              >
                {segment.label}
              </a>
            );
        }
      })}
    </>
  );
}

function BlockView({
  block,
  onError,
}: {
  readonly block: MarkdownBlock;
  readonly onError?: (text: string) => void;
}) {
  switch (block.kind) {
    case 'heading': {
      const cls = `md-heading md-h${block.level}`;
      return (
        <div className={cls} role="heading" aria-level={block.level}>
          <InlineRuns segments={block.inlines} {...(onError ? { onError } : {})} />
        </div>
      );
    }
    case 'code':
      return (
        <pre className="md-code-block" data-lang={block.language || undefined}>
          <code>{block.content}</code>
        </pre>
      );
    case 'quote':
      return (
        <blockquote className="md-quote">
          <InlineRuns segments={block.inlines} {...(onError ? { onError } : {})} />
        </blockquote>
      );
    case 'list': {
      const Tag = block.ordered ? 'ol' : 'ul';
      return (
        <Tag className="md-list">
          {block.items.map((item, idx) => (
            <li key={idx}>
              <InlineRuns segments={item} {...(onError ? { onError } : {})} />
            </li>
          ))}
        </Tag>
      );
    }
    case 'paragraph':
      return (
        <p className="md-paragraph">
          <InlineRuns segments={block.inlines} {...(onError ? { onError } : {})} />
        </p>
      );
  }
}

export function MarkdownContent({ text, onError }: MarkdownContentProps) {
  const blocks = parseMarkdownBlocks(text);
  return (
    <div className="md-content">
      {blocks.map((block, idx) => (
        <BlockView key={idx} block={block} {...(onError ? { onError } : {})} />
      ))}
    </div>
  );
}

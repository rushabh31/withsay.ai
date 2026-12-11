import defaultMdxComponents from 'fumadocs-ui/mdx';
import { Tab, Tabs } from 'fumadocs-ui/components/tabs';
import { Step, Steps } from 'fumadocs-ui/components/steps';
import type { MDXComponents } from 'mdx/types';
import type { ReactNode } from 'react';

const stampClass = { VERIFIED: 'v', CONTRADICTED: 'c', UNVERIFIABLE: 'u', STALE: 's' } as const;

/** A verdict stamp, as on the website's receipts: <Stamp>VERIFIED</Stamp>. The word always carries the meaning. */
export function Stamp({ children }: { children: keyof typeof stampClass }) {
  return <span className={`stamp ${stampClass[children] ?? 's'}`}>{children}</span>;
}

/** Text struck in place, kept readable: <Struck>pushed to origin/main</Struck>. */
export function Struck({ children }: { children: ReactNode }) {
  return <s className="struck">{children}</s>;
}

export function getMDXComponents(components?: MDXComponents) {
  return {
    ...defaultMdxComponents,
    Tab,
    Tabs,
    Step,
    Steps,
    Stamp,
    Struck,
    ...components,
  } satisfies MDXComponents;
}

export const useMDXComponents = getMDXComponents;

declare global {
  type MDXProvidedComponents = ReturnType<typeof getMDXComponents>;
}

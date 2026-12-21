import { nodes as defaultNodes, Tag } from '@markdoc/markdoc'
import { slugifyWithCounter } from '@sindresorhus/slugify'
import { load as yamlLoad } from 'js-yaml'

import { DocLink } from '@/components/DocLink'
import { DocsLayout } from '@/components/DocsLayout'
import { Fence } from '@/components/Fence'

let documentSlugifyMap = new Map()

const nodes = {
  document: {
    ...defaultNodes.document,
    render: DocsLayout,
    transform(node, config) {
      documentSlugifyMap.set(config, slugifyWithCounter())

      return new Tag(
        this.render,
        {
          frontmatter: yamlLoad(node.attributes.frontmatter),
          nodes: node.children,
        },
        node.transformChildren(config),
      )
    },
  },
  heading: {
    ...defaultNodes.heading,
    transform(node, config) {
      let slugify = documentSlugifyMap.get(config)
      let attributes = node.transformAttributes(config)
      let children = node.transformChildren(config)
      let text = children.filter((child) => typeof child === 'string').join(' ')
      let id = attributes.id ?? slugify(text)

      return new Tag(
        `h${node.attributes.level}`,
        { ...attributes, id },
        children,
      )
    },
  },
  link: {
    ...defaultNodes.link,
    render: DocLink,
  },
  table: {
    ...defaultNodes.table,
    transform(node, config) {
      const table = new Tag(
        this.render,
        node.transformAttributes(config),
        node.transformChildren(config),
      )
      return new Tag('div', { className: 'overflow-x-auto' }, [table])
    },
  },
  th: {
    ...defaultNodes.th,
    attributes: {
      ...defaultNodes.th.attributes,
      scope: {
        type: String,
        default: 'col',
      },
    },
  },
  fence: {
    render: Fence,
    attributes: {
      language: {
        type: String,
      },
      content: {
        type: String,
      },
    },
    transform(node, config) {
      const { language } = node.transformAttributes(config)
      // Markdoc splits fences into children around variables. Use the
      // original source so lines on both sides survive substitution.
      let content = node.attributes.content ?? ''

      // Replace {% $variable.path %} with actual values from config.variables
      if (config.variables) {
        content = content.replace(/\{%\s*\$([a-zA-Z0-9._]+)\s*%\}/g, (match, path) => {
          const parts = path.split('.')
          let value = config.variables

          for (const part of parts) {
            if (value && typeof value === 'object') {
              value = value[part]
            } else {
              return match // Return original if path not found
            }
          }

          return value !== undefined ? String(value) : match
        })
      }

      return new Tag(this.render, { language }, [content])
    },
  },
}

export default nodes

<script setup lang="ts">
import { ref } from 'vue'
import UserName from './UserName.vue'

const props = defineProps<{ title: string }>()
const count = ref<number>(0)

function add(step: number) {
  count.value += step
}
</script>

<template>
  <div :class="{ active: count > 0 }" class="card" @click="add(1)" v-if="props.title">
    {{ title.toUpperCase() }} and {{ count }} text
    <UserName v-for="(user, i) in users" :key="user.id" #default="{ item }" />
  </div>
</template>

<style lang="scss" scoped>
$gap: 4px;

.card {
  &:hover { color: rgba(0, 0, 0, .5); }
  .title { margin: $gap; }
}
</style>

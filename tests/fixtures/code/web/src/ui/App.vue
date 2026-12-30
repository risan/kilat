<script setup lang="ts">
import UserCard from "./UserCard.vue";
import { ref } from "tiny";

const people = ref([]);
function choose(person: string) {}
</script>

<template>
  <UserCard v-for="person in people" :key="person" class="card wide" @click="choose(person)" />
  <user-card>{{ people }}</user-card>
  <GlobalButton />
</template>

<style scoped>
.card { color: red; }
</style>
